//! 时间管线回归：未装时钟插件时 `ecsui::info!` 的时间戳必须非零且单调；
//! 装上 mock 后读取必须走 mock，Drop 之后恢复真实时钟。

use ecsui::core::log::{Event, Level, Sink, clear_sinks, install_sink, set_max_level};
use ecsui::core::time::{clock_now_ns, is_clock_installed, mock};
use std::sync::{Arc, Mutex};

/// 记录事件时间戳的最小 sink。
#[derive(Default)]
struct TimeSink(Mutex<Vec<u64>>);

impl Sink for TimeSink {
    fn emit(&self, event: &Event<'_>) {
        self.0.lock().expect("sink poisoned").push(event.time_ns);
    }
}

struct SharedSink(Arc<TimeSink>);

impl Sink for SharedSink {
    fn emit(&self, event: &Event<'_>) {
        self.0.emit(event);
    }
}

// Clock installation is process-wide. Keep real-clock reads and mock teardown
// inside the same fixture lock, not only the lifetime of the mock handle.
static CLOCK_STATE: Mutex<()> = Mutex::new(());

#[test]
fn std_auto_anchors_first_log_and_stays_monotonic() {
    let _serial = CLOCK_STATE.lock().unwrap();

    clear_sinks();
    set_max_level(Level::Info);
    let sink = Arc::new(TimeSink::default());
    let handle = Arc::clone(&sink);
    install_sink(Box::new(SharedSink(sink)));

    assert!(is_clock_installed(), "std auto-anchors");

    ecsui::info!("first");
    std::thread::sleep(std::time::Duration::from_millis(2));
    ecsui::info!("second");

    let recs = handle.0.lock().expect("sink poisoned");
    assert_eq!(recs.len(), 2);
    // 2 ms 睡眠在任何可信时钟上都会产生 >= 500 µs 的差值。
    assert!(
        recs[1] > recs[0],
        "second time_ns {} must exceed first {}",
        recs[1],
        recs[0],
    );
    assert!(
        recs[1] - recs[0] > 500_000,
        "delta {} ns too small — clock likely stuck",
        recs[1] - recs[0],
    );
}

#[test]
fn mock_install_routes_clock_reads_through_mock_buffer() {
    let _serial = CLOCK_STATE.lock().unwrap();
    let _guard = mock::install();
    mock::set_ns(42_000);
    assert_eq!(clock_now_ns(), 42_000);
    mock::advance_ms(10);
    assert_eq!(clock_now_ns(), 42_000 + 10_000_000);
}

#[test]
fn mock_drop_restores_real_clock_source() {
    let _serial = CLOCK_STATE.lock().unwrap();
    let baseline = clock_now_ns();
    {
        let _guard = mock::install();
        mock::set_ns(1);
        assert_eq!(clock_now_ns(), 1);
    }
    let after = clock_now_ns();
    assert!(
        after >= baseline,
        "real clock non-monotonic across mock lifetime: baseline={baseline} after={after}"
    );
    assert_ne!(after, 1, "mock leaked past its guard");
}
