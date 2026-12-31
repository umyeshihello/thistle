//! Returning memory to the system.

/// The allocator of Linux keeps freed memory for later, which after decoding
/// images or leaving a large page is far more than it is going to need. This
/// can take a few milliseconds. Other systems do not need it.
pub fn give_back() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(keep: usize) -> i32;
        }
        // SAFETY: it can be called at any time and from any thread.
        unsafe { malloc_trim(0) };
    }
}
