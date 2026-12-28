// Copyright (C) 2026 Koimsurai
// SPDX-License-Identifier: AGPL-3.0-only
// Additional terms under section 7 of the license: see NOTICE.

//! Ctrl pressed and released twice in a row, from any program: the quick search box opens on it
//! while Arke runs in the background.
//!
//! A low-level keyboard hook on a thread of its own (Windows calls it from that thread). It only
//! looks at the Ctrl key and at whether some other key went down in between, and sends a ping;
//! what is typed is never recorded. Like the Win+E hook (`e_hook`), the procedure must answer at
//! once (Windows drops a hook that answers slower than `LowLevelHooksTimeout`), so the thread is
//! kept responsive (no EcoQoS, time-critical priority) and does nothing but compare a few
//! atomics and send.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use parking_lot::Mutex;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::{GetCurrentThread, THREAD_PRIORITY_TIME_CRITICAL};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, HC_ACTION, KBDLLHOOKSTRUCT, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_ALLINPUT, SetWindowsHookExW,
    WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};
use windows::core::Owned;

/// Virtual key of Ctrl (either one; the hook reports the left or right code).
const VK_CONTROL: u32 = 0x11;
const VK_LCONTROL: u32 = 0xA2;
const VK_RCONTROL: u32 = 0xA3;
/// How soon the second press must come (the app pairs presses with the same window).
const DOUBLE_MS: u32 = 500;

static TARGET: Mutex<Option<flume::Sender<()>>> = Mutex::new(None);
/// Tick of the last Ctrl press and release with nothing else in between, 0 when none.
static CTRL_AT: AtomicU32 = AtomicU32::new(0);
/// Ctrl is held.
static CTRL_DOWN: AtomicBool = AtomicBool::new(false);
/// Another key went down while Ctrl was held: its release is no press of Ctrl alone.
static CTRL_USED: AtomicBool = AtomicBool::new(false);

/// The running hook, removed when dropped.
pub struct DoubleCtrl {
    stopped: Arc<AtomicBool>,
}

impl DoubleCtrl {
    /// Installs the hook on a new thread; each double Ctrl press arrives on `tx`.
    pub fn start(tx: flume::Sender<()>) -> Option<Self> {
        *TARGET.lock() = Some(tx);
        let stopped = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stopped);
        let spawned = std::thread::Builder::new()
            .name("double-ctrl-hook".into())
            .spawn(move || run(&flag));
        if spawned.is_err() {
            *TARGET.lock() = None;
            return None;
        }
        Some(Self { stopped })
    }
}

impl Drop for DoubleCtrl {
    fn drop(&mut self) {
        // The thread looks at it each time it wakes (at least every 200 ms).
        self.stopped.store(true, Ordering::SeqCst);
        *TARGET.lock() = None;
    }
}

fn run(stopped: &AtomicBool) {
    keep_responsive();
    CTRL_AT.store(0, Ordering::SeqCst);
    CTRL_DOWN.store(false, Ordering::SeqCst);
    CTRL_USED.store(false, Ordering::SeqCst);
    // SAFETY: the module handle of our own exe; the procedure lives in it for the whole run.
    let module = unsafe { GetModuleHandleW(None) }.ok();
    // SAFETY: `on_key` matches HOOKPROC and stays valid; the hook is removed on this thread.
    let hook =
        match unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), module.map(Into::into), 0) }
        {
            // SAFETY: the installed hook's handle is owned from here on; its `Drop` removes it.
            Ok(hook) => unsafe { Owned::new(hook) },
            Err(err) => {
                log::warn!("double Ctrl hook: cannot install: {err}");
                return;
            }
        };
    log::info!("double Ctrl hook: on");
    let mut msg = MSG::default();
    while !stopped.load(Ordering::SeqCst) {
        // Windows calls `on_key` from inside PeekMessageW. Nothing on this thread has a window,
        // so the messages themselves need no dispatching.
        // SAFETY: msg is a valid out pointer; reads this thread's own queue.
        while unsafe { PeekMessageW(&raw mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {}
        // Sleeps until a key or message arrives, looking at the stop flag at least every 200 ms.
        // SAFETY: no handles, the thread reads its own queue.
        unsafe { MsgWaitForMultipleObjectsEx(None, 200, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
    }
    drop(hook);
    log::info!("double Ctrl hook: off");
}

/// Keeps this thread out of EcoQoS and at time-critical priority, as the Win+E hook does: the
/// resident process turns EcoQoS on for everything, and a throttled hook answers Windows late.
fn keep_responsive() {
    use windows::Win32::System::Threading::{
        SetThreadInformation, SetThreadPriority, THREAD_POWER_THROTTLING_CURRENT_VERSION,
        THREAD_POWER_THROTTLING_EXECUTION_SPEED, THREAD_POWER_THROTTLING_STATE,
        ThreadPowerThrottling,
    };
    let state = THREAD_POWER_THROTTLING_STATE {
        Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: 0,
    };
    // SAFETY: the current thread's pseudo handle is always valid to pass to thread calls.
    let thread = unsafe { GetCurrentThread() };
    // SAFETY: thread is this thread's pseudo handle; state is a valid
    // THREAD_POWER_THROTTLING_STATE of the size passed.
    let unthrottled = unsafe {
        SetThreadInformation(
            thread,
            ThreadPowerThrottling,
            (&raw const state).cast(),
            u32::try_from(std::mem::size_of::<THREAD_POWER_THROTTLING_STATE>()).unwrap_or(12),
        )
    };
    if let Err(err) = unthrottled {
        log::debug!("double Ctrl hook: could not opt out of EcoQoS: {err}");
    }
    // SAFETY: thread is this thread's pseudo handle; only this thread changes.
    if let Err(err) = unsafe { SetThreadPriority(thread, THREAD_PRIORITY_TIME_CRITICAL) } {
        log::debug!("double Ctrl hook: could not raise its priority: {err}");
    }
}

/// The low-level keyboard procedure: keep it short, Windows drops hooks that answer slowly.
unsafe extern "system" fn on_key(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION.cast_signed() {
        // SAFETY: for WH_KEYBOARD_LL with HC_ACTION, lparam points to a KBDLLHOOKSTRUCT.
        let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let msg = u32::try_from(wparam.0).unwrap_or(0);
        let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
        // The generic Ctrl code, or the left or right one the hook reports.
        let ctrl = matches!(info.vkCode, VK_CONTROL | VK_LCONTROL | VK_RCONTROL);
        if ctrl {
            if down {
                CTRL_DOWN.store(true, Ordering::SeqCst);
            } else if up && CTRL_DOWN.swap(false, Ordering::SeqCst) {
                // Used with another key (Ctrl+C): not a press of Ctrl alone.
                if CTRL_USED.swap(false, Ordering::SeqCst) {
                    CTRL_AT.store(0, Ordering::SeqCst);
                } else {
                    // SAFETY: plain Win32 call; reads the tick count.
                    let now = unsafe { GetTickCount() };
                    let last = CTRL_AT.load(Ordering::SeqCst);
                    let double = last != 0 && now.wrapping_sub(last) <= DOUBLE_MS;
                    CTRL_AT.store(if double { 0 } else { now }, Ordering::SeqCst);
                    if double && let Some(tx) = TARGET.lock().as_ref() {
                        let _ = tx.try_send(());
                    }
                }
            }
        } else if down {
            // Another key went down: two Ctrl presses around it are not a double press.
            CTRL_AT.store(0, Ordering::SeqCst);
            CTRL_USED.store(true, Ordering::SeqCst);
        }
    }
    // SAFETY: passes the event on, as a hook that does not take it must.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}
