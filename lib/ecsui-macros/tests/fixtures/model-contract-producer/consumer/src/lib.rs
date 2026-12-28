#![no_std]

use ecsui::core::model::{BindType, Model};
use model_contract_producer::SmallMeter;

/// 通过重导出的模型句柄读取 `SmallMeter` 的当前值。
///
/// # 参数
/// - `handle`: `SmallMeter` 的模型句柄引用
///
/// # 返回值
/// 句柄内部保存的 `u8` 读数
pub fn read_reexported_model(handle: &<SmallMeter as Model>::Handle) -> u8 {
    handle.value()
}

/// 通过 `BindType` 关联的共享句柄把读数写为 7 并读取视觉修订号。
///
/// # 参数
/// - `handle`: `SmallMeter` 的共享句柄，调用后被设为 7
pub fn use_shared_alias(handle: <SmallMeter as BindType>::Shared) {
    handle.set_value(7);
    let _ = handle.visual_revision();
}

/// 在启用 `extra` feature 时读取 `SmallMeter` 的条件观察器。
///
/// # 参数
/// - `handle`: `SmallMeter` 的模型句柄引用
///
/// # 返回值
/// 条件观察器当前是否为真
#[cfg(feature = "extra")]
pub fn read_conditional_observer(handle: &<SmallMeter as Model>::Handle) -> bool {
    handle.has_feature()
}

#[ecsui::model]
pub struct LocalCounter {
    value: u8,
}

#[ecsui::model]
impl LocalCounter {
    /// 把本地计数器的值加一。
    pub fn increment(&mut self) {
        self.value += 1;
    }
}

#[cfg(test)]
extern crate std;

#[cfg(test)]
mod tests {
    use super::*;
    use ecsui::prelude::App;
    use model_contract_producer::facade::{MeterError, Pulse};
    use std::{cell::Cell, rc::Rc};

    /// 验证跨 crate 重导出的模型契约：列表效果订阅、共享句柄、条件观察器、带错误检查的写入与本地模型均按预期工作。
    #[test]
    fn reexported_contracts_work_across_crate_boundaries() {
        use ecsui::core::model::{ModelItemEffect, ModelList};

        let mut app = App::headless(1, 1);
        let meters = app.add_model(ModelList::from([SmallMeter::new(0)])).finish();
        let (id, meter) = meters.entries().next().unwrap();
        let calls = Rc::new(Cell::new(0));
        let received = calls.clone();
        meters
            .on_effect(move |effect: &ModelItemEffect<Pulse>| {
                assert_eq!(effect.id, id);
                assert_eq!(effect.event.0, 1);
                received.set(received.get() + 1);
            })
            .unwrap();
        meter.set_value(1);
        assert_eq!(calls.get(), 1);
        // 同一测试内顺序执行，避免不同 App 的 reactive 作用域在测试间残留
        let mut app = App::headless(16, 16);
        let meter = app.add_model(SmallMeter::new(3)).finish();
        let shared: <SmallMeter as BindType>::Shared = meter.clone();
        assert_eq!(read_reexported_model(&meter), 3);
        assert!(shared.is_active());
        #[cfg(feature = "extra")]
        assert!(!read_conditional_observer(&meter));
        assert_eq!(meter.visual_revision(), 0);

        let pulses = Rc::new(Cell::new(0));
        let recorded = Rc::clone(&pulses);
        meter
            .on_effect(move |pulse: &Pulse| {
                assert_eq!(pulse.0, 1);
                recorded.set(recorded.get() + 1);
            })
            .unwrap();
        assert!(matches!(shared.set_checked(3), Err(MeterError::Unchanged)));
        assert_eq!(meter.value(), 3);
        assert_eq!(meter.visual_revision(), 0);
        assert_eq!(pulses.get(), 0);

        assert!(shared.set_checked(7).is_ok());
        assert_eq!(meter.value(), 7);
        assert!(!meter.has_pending_pulse());
        assert_eq!(meter.visual_revision(), 1);
        assert_eq!(pulses.get(), 1);

        let local = app.add_model(LocalCounter { value: 0 }).finish();
        local.increment();
        assert_eq!(
            ecsui::core::model::ModelHandle::read(&local, |data| data.value),
            1
        );
    }
}
