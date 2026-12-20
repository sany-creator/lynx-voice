//! A live TSF session is required before opening the microphone.
use super::wide;
extern "C" {
    fn output_begin() -> i32;
    fn output_update(value: *const u16) -> i32;
    fn output_finish(value: *const u16) -> i32;
    fn output_cancel();
}

pub struct Output {
    active: bool,
}
impl Output {
    pub fn begin() -> Result<Self, ()> {
        match unsafe { output_begin() } {
            1 => Ok(Self { active: true }),
            _ => Err(()),
        }
    }
    pub fn update(&self, text: &str) -> Result<(), ()> {
        match unsafe { output_update(wide(text).as_ptr()) } {
            1 => Ok(()),
            _ => Err(()),
        }
    }
    pub fn commit(mut self, text: &str) -> Result<(), ()> {
        self.active = false;
        match unsafe { output_finish(wide(text).as_ptr()) } {
            1 => Ok(()),
            _ => Err(()),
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
