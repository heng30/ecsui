#[cfg(any(test, feature = "test-hooks"))]
pub mod ringbuf;
#[cfg(any(test, feature = "test-hooks"))]
pub mod stderr;

#[cfg(any(test, feature = "test-hooks"))]
pub use ringbuf::{LoggedRecord, RingBufferHandle, RingBufferSink};
#[cfg(any(test, feature = "test-hooks"))]
pub use stderr::StderrSink;
