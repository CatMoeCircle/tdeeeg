//! Windows child HWND used as the D3D11 video overlay target.
#[cfg(windows)]
use windows::core::w;
#[cfg(windows)]
use windows::Win32::Foundation::HWND;
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, SetWindowPos, ShowWindow, SWP_NOZORDER, SW_HIDE, SW_SHOW,
    WS_CHILD, WS_CLIPSIBLINGS, WS_EX_NOPARENTNOTIFY,
};

pub struct VideoSurface {
    #[cfg(windows)]
    hwnd: HWND,
}
impl VideoSurface {
    #[cfg(windows)]
    pub fn create(
        parent: isize,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        ppp: f32,
    ) -> Result<Self, String> {
        let parent = HWND(parent as *mut core::ffi::c_void);
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOPARENTNOTIFY,
                w!("STATIC"),
                w!(""),
                WS_CHILD | WS_CLIPSIBLINGS,
                0,
                0,
                1,
                1,
                Some(parent),
                None,
                None,
                None,
            )
            .map_err(|e| e.to_string())?
        };
        let surface = Self { hwnd };
        surface.set_rect(x, y, width, height, ppp)?;
        unsafe {
            let _ = ShowWindow(surface.hwnd, SW_SHOW);
        }
        Ok(surface)
    }
    #[cfg(windows)]
    pub fn set_rect(
        &self,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        ppp: f32,
    ) -> Result<(), String> {
        let x = (x * ppp).round().max(0.0) as i32;
        let y = (y * ppp).round().max(0.0) as i32;
        let width = (width * ppp).round().max(1.0) as i32;
        let height = (height * ppp).round().max(1.0) as i32;
        unsafe {
            SetWindowPos(self.hwnd, None, x, y, width, height, SWP_NOZORDER)
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
    #[cfg(windows)]
    pub fn handle(&self) -> isize {
        self.hwnd.0 as isize
    }
    #[cfg(not(windows))]
    pub fn create(_: isize, _: f32, _: f32, _: f32, _: f32, _: f32) -> Result<Self, String> {
        Err("视频播放仅支持 Windows".into())
    }
    #[cfg(not(windows))]
    pub fn set_rect(&self, _: f32, _: f32, _: f32, _: f32, _: f32) -> Result<(), String> {
        Ok(())
    }
    #[cfg(not(windows))]
    pub fn handle(&self) -> isize {
        0
    }
}
impl Drop for VideoSurface {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
