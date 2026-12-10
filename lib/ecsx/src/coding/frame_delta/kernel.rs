/// Execution kernel for validated frame residual blocks.
///
/// Implementations must add every residual with modulo-256 arithmetic. The
/// decode plan supplies equal literal lengths, nonempty patterns, and complete
/// output ranges after syntax and bounds validation.
pub trait FrameDeltaKernel {
    fn add_literals(&mut self, output: &mut [u8], residuals: &[u8]);

    fn add_repeat(&mut self, output: &mut [u8], residual: u8);

    fn add_pattern(&mut self, output: &mut [u8], residuals: &[u8]);
}

/// Portable allocation-free frame residual execution.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScalarFrameDelta;

impl FrameDeltaKernel for ScalarFrameDelta {
    fn add_literals(&mut self, output: &mut [u8], residuals: &[u8]) {
        debug_assert_eq!(output.len(), residuals.len());
        for (output, residual) in output.iter_mut().zip(residuals) {
            *output = output.wrapping_add(*residual);
        }
    }

    fn add_repeat(&mut self, output: &mut [u8], residual: u8) {
        for output in output {
            *output = output.wrapping_add(residual);
        }
    }

    fn add_pattern(&mut self, output: &mut [u8], residuals: &[u8]) {
        debug_assert!(!residuals.is_empty());
        for (offset, output) in output.iter_mut().enumerate() {
            *output = output.wrapping_add(residuals[offset % residuals.len()]);
        }
    }
}
