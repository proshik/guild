use std::{
    ffi::c_void,
    time::{Duration, Instant},
};

type StringRef = *const c_void;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithCString(
        allocator: *const c_void,
        bytes: *const libc::c_char,
        encoding: u32,
    ) -> StringRef;
    fn CFRelease(value: StringRef);
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionCreateWithName(
        kind: StringRef,
        level: u32,
        name: StringRef,
        id: *mut u32,
    ) -> i32;
    fn IOPMAssertionRelease(id: u32) -> i32;
}

#[derive(Default)]
pub(super) struct Power {
    held: Option<u32>,
    retry: Option<Instant>,
}

impl Power {
    pub fn reconcile(&mut self, working: bool) {
        let now = Instant::now();
        if working == self.held.is_some() || self.retry.is_some_and(|at| at > now) {
            return;
        }
        let result = match self.held {
            Some(id) => release(id).map(|_| None),
            None => acquire().map(Some),
        };
        match result {
            Ok(held) => {
                self.held = held;
                self.retry = None;
            }
            Err(code) => {
                eprintln!("Cannot set idle sleep assertion to {working}: {code}");
                self.retry = Some(now + Duration::from_secs(5));
            }
        }
    }
}

impl Drop for Power {
    fn drop(&mut self) {
        self.retry = None;
        self.reconcile(false);
    }
}

fn release(id: u32) -> Result<(), i32> {
    // Only the successful create below populates `held`.
    match unsafe { IOPMAssertionRelease(id) } {
        0 => Ok(()),
        code => Err(code),
    }
}

fn acquire() -> Result<u32, i32> {
    const UTF8: u32 = 0x08000100;
    const LEVEL_ON: u32 = 255;
    let mut id = 0;
    // Both owned CF strings outlive the synchronous call; the assertion owns its copy.
    unsafe {
        let kind = CFStringCreateWithCString(
            std::ptr::null(),
            c"PreventUserIdleSystemSleep".as_ptr(),
            UTF8,
        );
        let name =
            CFStringCreateWithCString(std::ptr::null(), c"Guild agent working".as_ptr(), UTF8);
        let result = if kind.is_null() || name.is_null() {
            -1
        } else {
            IOPMAssertionCreateWithName(kind, LEVEL_ON, name, &mut id)
        };
        if !kind.is_null() {
            CFRelease(kind);
        }
        if !name.is_null() {
            CFRelease(name);
        }
        if result == 0 { Ok(id) } else { Err(result) }
    }
}
