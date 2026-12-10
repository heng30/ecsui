//! 从外部 crate 安装自定义 sink，验证日志宏在跨 crate 调用点上可用。

use std::sync::Mutex;

use ecsui::core::log::{Event, Level, Sink, clear_sinks, install_sink, set_max_level};

struct Record {
    level: Level,
    target: &'static str,
    message: String,
}

#[derive(Default)]
struct CollectSink(Mutex<Vec<Record>>);

impl Sink for CollectSink {
    fn emit(&self, event: &Event<'_>) {
        self.0.lock().expect("sink poisoned").push(Record {
            level: event.meta.level,
            target: event.meta.target,
            message: std::format!("{}", event.args),
        });
    }
}

#[test]
fn info_reaches_installed_sink_from_external_crate() {
    clear_sinks();
    set_max_level(Level::Trace);
    let sink = std::sync::Arc::new(CollectSink::default());
    let handle = std::sync::Arc::clone(&sink);
    install_sink(Box::new(SharedSink(sink)));

    ecsui::info!("hello {}", 42);
    ecsui::warn!("v={:?}", vec![1, 2, 3]);
    ecsui::error!(target: "custom", "boom {:x}", 255);

    let records = handle.0.lock().expect("sink poisoned");
    assert_eq!(records.len(), 3);
    assert_eq!(records[0].level, Level::Info);
    assert_eq!(records[0].message, "hello 42");
    assert_eq!(records[1].level, Level::Warn);
    assert_eq!(records[1].message, "v=[1, 2, 3]");
    assert_eq!(records[2].level, Level::Error);
    assert_eq!(records[2].target, "custom");
    assert_eq!(records[2].message, "boom ff");
}

struct SharedSink(std::sync::Arc<CollectSink>);

impl Sink for SharedSink {
    fn emit(&self, event: &Event<'_>) {
        self.0.emit(event);
    }
}
