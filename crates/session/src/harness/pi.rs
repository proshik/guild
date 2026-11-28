use std::ffi::OsString;

use super::{Harness, HarnessKind};
use crate::PermissionMode;

/// Pi's native interactive CLI. Only Guild-owned fresh launches are supported.
pub struct PiHarness;

impl PiHarness {
    /// The scoped extension accepts UTF-8 text and preserves embedded newlines.
    pub fn validate_prompt(prompt: Option<&str>) -> Result<(), &'static str> {
        if prompt.is_some_and(|text| text.contains('\0')) {
            return Err("Remove NUL bytes from the first Pi prompt and try again.");
        }
        Ok(())
    }
}

impl Harness for PiHarness {
    fn kind(&self) -> HarnessKind {
        HarnessKind::Pi
    }

    fn detect_in_front(&self, _: &str) -> bool {
        false
    }

    fn resumed_in(&self, _: &str) -> Option<String> {
        None
    }

    fn resume_args(&self, _: &str) -> Vec<OsString> {
        Vec::new()
    }

    fn approval_args(&self, _: PermissionMode) -> Vec<OsString> {
        Vec::new()
    }

    fn version_floor(&self) -> Option<(u32, u32)> {
        Some((1, 7))
    }
}
