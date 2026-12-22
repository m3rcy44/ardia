use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};

pub(crate) fn end_process(code: i32) -> ! {
    unsafe {
        TerminateProcess(GetCurrentProcess(), code as u32);
        libc::_exit(code)
    }
}
