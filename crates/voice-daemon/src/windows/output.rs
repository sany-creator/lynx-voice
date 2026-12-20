//! The output choice is immutable for an utterance. Only an absent TSF
//! endpoint allows final-only delivery. Never replay an ambiguous commit.
use super::wide;
extern "C" {
    fn output_begin() -> i32;
    fn output_update(value: *const u16) -> i32;
    fn output_finish(value: *const u16) -> i32;
    fn output_cancel();
    fn submit(value: *const u16) -> i32;
}
pub struct Output {
    active: bool,
}
impl Output {
    pub fn is_inline(&self) -> bool {
        self.active
    }
    pub fn begin() -> Result<Self, &'static str> {
        match unsafe { output_begin() } {
            1 => Ok(Self { active: true }),
            0 => Ok(Self { active: false }),
            _ => Err("commit_failed"),
        }
    }
    pub fn update(&self, text: &str) -> Result<(), &'static str> {
        if self.active && !text.is_empty() && unsafe { output_update(wide(text).as_ptr()) } == 0 {
            return Err("commit_failed");
        }
        Ok(())
    }
    pub fn commit(mut self, text: &str) -> Result<bool, &'static str> {
        let value = wide(text);
        if self.active {
            let sent = unsafe { output_finish(value.as_ptr()) };
            self.active = false;
            return if sent == 1 {
                Ok(true)
            } else {
                Err("commit_failed")
            };
        }
        match unsafe { submit(value.as_ptr()) } {
            1 => Ok(true),
            0 => Ok(false),
            _ => Err("commit_failed"),
        }
    }
}
impl Drop for Output {
    fn drop(&mut self) {
        if self.active {
            unsafe { output_cancel() }
        }
    }
}
