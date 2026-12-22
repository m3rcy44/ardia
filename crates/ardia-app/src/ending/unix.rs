pub(crate) fn end_process(code: i32) -> ! {
    unsafe { libc::_exit(code) }
}
