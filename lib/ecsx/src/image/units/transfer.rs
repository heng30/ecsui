use super::DecodedUnit;
use crate::image::{RegionMemoryPlan, SampleLayout, SurfaceCopyError, SurfaceMemoryPlan};

impl DecodedUnit<'_> {
    /// 将选中的采样放置到整个表面中各自原有的坐标处。
    ///
    /// 在写入任何数据之前会检查描述符、容量与实际目标地址。其他采样、缺失平面、
    /// 内边距与输出后缀都会保留，包括位于同一亚字节像素字节内的相邻采样。
    /// 源可以是调用方可复用的单元缓冲区。不执行分配、颜色转换或解码；
    /// 也不校验其他单元是否已填满整个表面。
    ///
    /// ```
    /// use ecsx::{image::{ColorDescription, SampleLayout, SurfaceDescriptor,
    ///     SurfaceRequirements, UnitGroup}, coding::CodingRecord};
    /// let surface = SurfaceDescriptor::new(9, 1, SampleLayout::A1, ColorDescription::NONE).unwrap();
    /// let group = UnitGroup::builder(surface, CodingRecord::RAW, &[0xe0, 0xa0, 0x40])
    ///     .with_tiles(3, 1).build().unwrap();
    /// let mut scratch = [0; 1];
    /// let decoded = group.get(1).unwrap().decode_plan(SurfaceRequirements::new())
    ///     .unwrap().decode_into(&mut scratch).unwrap();
    /// let target = surface.memory_plan(SurfaceRequirements::new().with_stride_multiple(8)).unwrap();
    /// let mut output = [0x5a; 8];
    /// decoded.copy_into(&mut output, target).unwrap();
    /// assert_eq!(output[0], 0b0101_0110); // Only samples 3..6 changed.
    /// assert_eq!(&output[1..], &[0x5a; 7]);
    /// ```
    pub fn copy_into(
        self,
        output: &mut [u8],
        plan: SurfaceMemoryPlan,
    ) -> Result<(), SurfaceCopyError> {
        self.copy_region_into(output, RegionMemoryPlan::whole(plan))
    }

    /// 仅将本单元与精确裁剪输出相交的部分放置到目标中。
    ///
    /// 其他采样、缺失平面、内边距与后缀字节保持不变。
    /// 写入前会检查源描述符与调用方缓冲区。这里复制的是已解码采样，
    /// 不会减少编解码器的暂存或工作量。
    pub fn copy_region_into(
        self,
        output: &mut [u8],
        plan: RegionMemoryPlan,
    ) -> Result<(), SurfaceCopyError> {
        if self.memory_plan().source_surface() != plan.source_surface() {
            return Err(SurfaceCopyError::SurfaceMismatch);
        }
        plan.memory_plan()
            .buffer_requirements()
            .validate(output)
            .map_err(SurfaceCopyError::Output)?;
        for plane in self.memory_plan().planes() {
            let source = self.plane(plane.index()).expect("decoded selected plane");
            plan.copy_plane(source, plane.index(), plane.source_region(), output);
        }
        Ok(())
    }

    /// 以 alpha 混合方式将已解码单元叠加到目标表面上。
    ///
    /// 仅对 `A8`、`RGBA8888` 与 `BGRA8888` 执行逐像素叠加；其他支持源叠加的布局退回 `copy_into` 复制。
    ///
    /// # 参数
    /// - `output`: 调用方提供的目标缓冲区。
    /// - `plan`: 目标表面的内存布局。
    ///
    /// # 返回值
    /// 成功完成叠加或复制时返回 `Ok(())`。
    ///
    /// # 错误
    /// 布局不支持源叠加、表面不匹配或输出缓冲区校验失败时返回 `SurfaceCopyError`。
    ///
    /// # Panic
    /// 描述符缺少预期的打包平面或行数据时 panic。
    pub(crate) fn source_over_into(
        self,
        output: &mut [u8],
        plan: SurfaceMemoryPlan,
    ) -> Result<(), SurfaceCopyError> {
        let layout = plan.surface().sample_layout();
        if !layout.supports_source_over() {
            return Err(SurfaceCopyError::UnsupportedSourceOver(layout));
        }
        if !matches!(
            layout,
            SampleLayout::A8 | SampleLayout::RGBA8888 | SampleLayout::BGRA8888
        ) {
            return self.copy_into(output, plan);
        }
        if self.memory_plan().source_surface() != plan.surface() {
            return Err(SurfaceCopyError::SurfaceMismatch);
        }
        plan.buffer_requirements()
            .validate(output)
            .map_err(SurfaceCopyError::Output)?;
        let source = self.plane(0).expect("alpha-bearing packed unit");
        let region = self
            .memory_plan()
            .plane(0)
            .expect("alpha-bearing packed unit")
            .source_region();
        let target = plan.plane(0).expect("alpha-bearing packed surface");
        let channels = if layout == SampleLayout::A8 { 1 } else { 4 };
        for row in 0..region.height() {
            let source = source
                .row(row)
                .expect("validated source row")
                .expect("selected source row");
            let offset = target.data_offset() as usize
                + (region.y() + row) as usize * target.stride() as usize
                + region.x() as usize * channels;
            let target = &mut output[offset..offset + region.width() as usize * channels];
            if channels == 1 {
                for (source, target) in source.iter().zip(target) {
                    *target = alpha_over(*source, *target);
                }
            } else {
                for (source, target) in source.chunks_exact(4).zip(target.chunks_exact_mut(4)) {
                    rgba_over(source, target);
                }
            }
        }
        Ok(())
    }
}

/// 对单通道 alpha 计算源覆盖目标的混合值。
///
/// # 参数
/// - `source`: 源 alpha 值。
/// - `target`: 目标 alpha 值，两者范围均为 `0..=255`。
///
/// # 返回值
/// 返回四舍五入后的混合 alpha 值。
fn alpha_over(source: u8, target: u8) -> u8 {
    let source = u32::from(source);
    let target = u32::from(target);
    ((source * 255 + target * (255 - source) + 127) / 255) as u8
}

/// 对 RGBA 像素执行源覆盖目标的 alpha 混合，并原地写入目标。
///
/// # 参数
/// - `source`: 源像素的 4 字节 RGBA 切片。
/// - `target`: 目标像素的可写 4 字节 RGBA 切片。
///
/// # Panic
/// 源或目标切片长度不足 4 字节时索引越界 panic。
fn rgba_over(source: &[u8], target: &mut [u8]) {
    let source_alpha = u32::from(source[3]);
    let target_alpha = u32::from(target[3]);
    let inverse = 255 - source_alpha;
    let output_alpha = source_alpha * 255 + target_alpha * inverse;
    if output_alpha == 0 {
        target.fill(0);
        return;
    }
    for channel in 0..3 {
        let numerator = u32::from(source[channel]) * source_alpha * 255
            + u32::from(target[channel]) * target_alpha * inverse;
        target[channel] = ((numerator + output_alpha / 2) / output_alpha) as u8;
    }
    target[3] = ((output_alpha + 127) / 255) as u8;
}

#[cfg(test)]
mod tests;
