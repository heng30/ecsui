#![no_std]

pub mod data {
    use ecsui::prelude::model;

    #[derive(Clone, Copy)]
    pub struct Change(u8);

    impl Change {
        /// 无任何变更的掩码值。
        pub const NONE: Self = Self(0);
        /// 视觉变更位的掩码值。
        pub const VISUAL: Self = Self(1);

        /// 判断当前变更掩码是否包含 `mask` 指定的全部位。
        ///
        /// # 参数
        /// - `mask`: 待检查的变更掩码
        ///
        /// # 返回值
        /// 当前掩码包含 `mask` 的所有位时返回 `true`
        pub fn contains(self, mask: Self) -> bool {
            self.0 & mask.0 == mask.0
        }
    }

    #[derive(Clone, Copy)]
    pub struct Pulse(pub u8);

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum MeterError {
        Unchanged,
    }

    pub type PulseAlias = Pulse;

    #[cfg(feature = "extra")]
    type ExtraFlag = bool;

    #[model(change = Change, watch(visual = Change::VISUAL))]
    pub struct Meter<T, const N: usize>
    where
        T: Copy + Eq + 'static,
    {
        /// 当前读数。
        #[observe]
        pub value: T,
        #[observe]
        pub(super) active: bool,
        #[cfg(feature = "extra")]
        #[observe]
        pub(super) feature_flag: ExtraFlag,
        #[cfg_attr(feature = "x", cfg(feature = "y"), doc = "条件读数。")]
        #[observe]
        pub(super) conditional_flag: bool,
        pub(super) pulses: [Option<Pulse>; N],
    }

    impl<T, const N: usize> Meter<T, N>
    where
        T: Copy + Eq + 'static,
    {
        /// 用给定初始值创建计量器，默认 `active` 为真并按 feature 初始化条件字段。
        ///
        /// # 参数
        /// - `value`: 初始读数
        ///
        /// # 返回值
        /// 新建的 `Meter`
        pub fn new(value: T) -> Self {
            Self {
                value,
                active: true,
                #[cfg(feature = "extra")]
                feature_flag: false,
                #[cfg(any(not(feature = "x"), feature = "y"))]
                conditional_flag: true,
                pulses: [None; N],
            }
        }
    }
}

mod methods {
    use ecsui::model;

    use super::data::{Change, MeterError, PulseAlias};

    #[model]
    impl<T, const N: usize> super::data::Meter<T, N>
    where
        T: Copy + Eq + 'static,
    {
        /// 计量器是否接受更新。
        #[observe]
        pub fn is_active(&self) -> bool {
            self.active
        }

        /// 读取计量器的条件标志是否就绪。
        #[cfg_attr(feature = "x", cfg(feature = "y"), doc = "条件观察器。")]
        #[observe]
        pub fn conditional_ready(&self) -> bool {
            self.conditional_flag
        }

        /// 在启用 `extra` feature 时返回 `feature_flag` 的值。
        #[cfg(feature = "extra")]
        #[observe]
        pub fn has_feature(&self) -> bool {
            self.feature_flag
        }

        /// 写入新读数并在首个脉冲槽记录一个脉冲，返回视觉变更掩码。
        ///
        /// # 参数
        /// - `value`: 新的读数
        ///
        /// # 返回值
        /// 固定返回 `Change::VISUAL`
        pub fn set_value(&mut self, value: T) -> Change {
            self.value = value;
            if let Some(first) = self.pulses.first_mut() {
                *first = Some(super::data::Pulse(1));
            }
            Change::VISUAL
        }

        /// 仅当新旧读数不同时写入并返回视觉变更掩码。
        ///
        /// # 参数
        /// - `value`: 新的读数
        ///
        /// # 返回值
        /// 写入成功返回 `Ok(Change::VISUAL)`；读数与当前值相同时返回 `Err(MeterError::Unchanged)`
        ///
        /// # 错误
        /// `value` 与当前读数相等时返回 `MeterError::Unchanged`
        pub fn set_checked(&mut self, value: T) -> Result<Change, MeterError> {
            if self.value == value {
                return Err(MeterError::Unchanged);
            }
            self.value = value;
            if let Some(first) = self.pulses.first_mut() {
                *first = Some(super::data::Pulse(1));
            }
            Ok(Change::VISUAL)
        }

        /// 返回首个脉冲槽的只读引用。
        ///
        /// # 返回值
        /// `pulses[0]` 的引用
        #[model(local)]
        const fn first_pulse(&self) -> &Option<super::data::Pulse> {
            &self.pulses[0]
        }

        /// 首个脉冲槽是否存有脉冲，即是否存在待消费的脉冲。
        pub fn has_pending_pulse(&self) -> bool {
            self.first_pulse().is_some()
        }

        /// 在未启用 `extra` feature 时取出并清空全部脉冲槽。
        ///
        /// # 返回值
        /// 替换前 `pulses` 数组的拥有值
        #[cfg(not(feature = "extra"))]
        #[effects]
        fn take_plain_pulses(&mut self) -> [Option<PulseAlias>; N] {
            core::mem::replace(&mut self.pulses, [None; N])
        }

        /// 在启用 `extra` feature 时取出并清空全部脉冲槽。
        ///
        /// # 返回值
        /// 替换前 `pulses` 数组的拥有值
        #[cfg(feature = "extra")]
        #[effects]
        fn take_extra_pulses(&mut self) -> [Option<PulseAlias>; N] {
            core::mem::replace(&mut self.pulses, [None; N])
        }
    }
}

pub mod facade {
    pub use super::data::{Meter as PublicMeter, MeterError, Pulse};
}

pub type SmallMeter = facade::PublicMeter<u8, 2>;
