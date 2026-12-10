/// 调用线程累计的 CPU 时间（用户态 + 内核态）。
/// 固件侧没有线程时钟可用，只有宿主测试（`test-hooks`）读得到。
pub(crate) fn now_ns() -> Option<u64> {
    #[cfg(all(
        any(test, feature = "test-hooks"),
        any(
            target_os = "linux",
            target_os = "android",
            target_os = "macos",
            target_os = "ios"
        )
    ))]
    {
        let mut time = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: the pointer names a writable timespec and the clock belongs to this thread.
        if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) } != 0 {
            return None;
        }
        let secs = u64::try_from(time.tv_sec).ok()?;
        let nanos = u64::try_from(time.tv_nsec)
            .ok()
            .filter(|&n| n < 1_000_000_000)?;
        secs.checked_mul(1_000_000_000)?.checked_add(nanos)
    }
    // Windows 宿主上的线程 CPU 时钟依赖 windows-sys，已随 std 后端一起移除。
    #[cfg(not(all(
        any(test, feature = "test-hooks"),
        any(
            target_os = "linux",
            target_os = "android",
            target_os = "macos",
            target_os = "ios"
        )
    )))]
    {
        None
    }
}

pub(crate) fn capability() -> &'static str {
    if cfg!(all(
        any(test, feature = "test-hooks"),
        any(
            target_os = "linux",
            target_os = "android",
            target_os = "macos",
            target_os = "ios"
        )
    )) {
        "optional-thread-clock"
    } else {
        "unavailable"
    }
}
