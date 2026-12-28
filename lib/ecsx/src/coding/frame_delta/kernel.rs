/// 已验证帧残差块的执行内核。
///
/// 实现必须按模 256 运算累加每个残差。经过语法与边界校验后，解码计划会提供
/// 等长的字面量、非空模式以及完整的输出区间。
pub trait FrameDeltaKernel {
    /// 将 `residuals` 中的字面量残差逐字节累加到 `output`。
    ///
    /// # 参数
    /// - `output`: 待更新的输出区间，长度与 `residuals` 相等。
    /// - `residuals`: 字面量残差切片。
    ///
    /// 运算按模 256 进行。
    fn add_literals(&mut self, output: &mut [u8], residuals: &[u8]);

    /// 将单个残差累加到输出的每个字节。
    ///
    /// # 参数
    /// - `output`: 待更新的输出区间。
    /// - `residual`: 要累加的残差值。
    fn add_repeat(&mut self, output: &mut [u8], residual: u8);

    /// 按残差序列的周期循环累加到输出。
    ///
    /// # 参数
    /// - `output`: 待更新的输出区间。
    /// - `residuals`: 非空的周期残差序列。
    fn add_pattern(&mut self, output: &mut [u8], residuals: &[u8]);
}

/// 可移植、零分配的帧残差执行内核。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScalarFrameDelta;

impl FrameDeltaKernel for ScalarFrameDelta {
    /// 逐字节按模 256 累加字面量残差。
    ///
    /// # 参数
    /// - `output`: 待更新的输出区间，长度与 `residuals` 相等。
    /// - `residuals`: 字面量残差切片。
    fn add_literals(&mut self, output: &mut [u8], residuals: &[u8]) {
        debug_assert_eq!(output.len(), residuals.len());
        for (output, residual) in output.iter_mut().zip(residuals) {
            *output = output.wrapping_add(*residual);
        }
    }

    /// 对输出每个字节按模 256 累加同一残差。
    ///
    /// # 参数
    /// - `output`: 待更新的输出区间。
    /// - `residual`: 要累加的残差。
    fn add_repeat(&mut self, output: &mut [u8], residual: u8) {
        for output in output {
            *output = output.wrapping_add(residual);
        }
    }

    /// 按残差序列周期循环并按模 256 累加到输出。
    ///
    /// # 参数
    /// - `output`: 待更新的输出区间。
    /// - `residuals`: 非空的周期残差序列。
    fn add_pattern(&mut self, output: &mut [u8], residuals: &[u8]) {
        debug_assert!(!residuals.is_empty());
        for (offset, output) in output.iter_mut().enumerate() {
            *output = output.wrapping_add(residuals[offset % residuals.len()]);
        }
    }
}
