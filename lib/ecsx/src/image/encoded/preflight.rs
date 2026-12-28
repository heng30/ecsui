use super::{EncodedImageError, EncodedImageView, groups::GroupSource};
use crate::{
    PayloadLimits,
    image::{
        CoverageBudget, DecodeUnitRef, SurfaceRequirements, UnitDecodeError, UnitGroup,
        UnitMemoryPlan, units::ScalarProfile,
    },
};

#[cfg(test)]
mod tests;

pub(crate) struct Preflight<'a> {
    limits: &'a PayloadLimits,
    budget: CoverageBudget,
    total_groups: usize,
    total_units: u64,
}

/// 面向基于源的 IMAGE 元数据与单元读取的受限校验。
///
/// 仅保留上限与计数器，不保留元数据或 DATA 借用。每个图像布局提交一次、每个已存储单元恰好提交一次，并在校验和扫描前对全部 DATA 字节计费。单次成功调用既不确立完整性，也不验证校验和；遍历与不可变源标识由调用方负责。
pub struct ImageValidation<'a> {
    inner: Preflight<'a>,
}

impl<'a> ImageValidation<'a> {
    /// 以给定上限创建初始计数为零的校验器。
    ///
    /// # Panic
    /// 实现中的 `expect` 假设零个组总能满足任意上限；该条件始终成立。
    pub fn new(limits: &'a PayloadLimits) -> Self {
        Self {
            inner: Preflight::new(limits, 0).expect("zero groups fit every limit"),
        }
    }

    /// 检查规范组区间、精确覆盖、受支持配置及组/单元总量上限，且不保留传入的布局。输入语法与解码尺寸上限在字节可用时由 `validate_unit` 检查。
    pub fn validate_layout(
        &mut self,
        image: super::EncodedImageLayout<'_>,
    ) -> Result<(), EncodedImageError> {
        self.inner.add_groups(image.group_count())?;
        image.validate_groups(&mut self.inner.budget)?;
        for index in 0..image.group_count() {
            let record = image.metadata.record(index)?;
            self.inner.spend(image.metadata.resolution_cost(record))?;
            let group = image.metadata.resolve_record(index, record)?.0;
            self.inner.add_units(group.selection.len() as u64)?;
            ScalarProfile::new(group.coding, group.surface.sample_layout()).map_err(|error| {
                EncodedImageError::Coding {
                    group: index,
                    error,
                }
            })?;
        }
        Ok(())
    }

    /// 使用常驻读取器的标量语法、解码尺寸上限与工作量计费校验一个完整单元。`group` 与 `ordinal` 用于诊断；调用方不得遗漏或重复单元。
    pub fn validate_unit(
        &mut self,
        group: usize,
        ordinal: usize,
        unit: DecodeUnitRef<'_>,
    ) -> Result<UnitMemoryPlan, EncodedImageError> {
        let profile = ScalarProfile::for_unit(unit)
            .map_err(|error| EncodedImageError::Coding { group, error })?;
        self.inner.unit(group, ordinal, unit, profile)
    }

    /// 对校验和输入工作量计费。校验和比较由既有完整性扫描器负责。
    pub fn charge_data(&mut self, bytes: u32) -> Result<(), EncodedImageError> {
        self.inner.spend(u64::from(bytes))
    }

    /// 返回当前已计入的工作量。
    pub fn work(&self) -> u64 {
        self.inner.work()
    }
    /// 已接纳布局声明的单元总数，而非已校验输入的数量。
    pub fn unit_count(&self) -> u64 {
        self.inner.total_units()
    }
}

impl<'a> Preflight<'a> {
    /// 创建受上限约束的预检状态，并对初始组数计费。
    ///
    /// # 错误
    /// 当 `groups` 超过 `max_raster_groups` 时返回 `EncodedImageError::TooManyGroups`。
    pub(crate) fn new(limits: &'a PayloadLimits, groups: usize) -> Result<Self, EncodedImageError> {
        let mut preflight = Self {
            limits,
            budget: CoverageBudget::new(limits.max_raster_work()),
            total_groups: 0,
            total_units: 0,
        };
        preflight.add_groups(groups)?;
        Ok(preflight)
    }

    /// 累加已接纳的组数并校验是否超过上限。
    ///
    /// # 错误
    /// 计数溢出返回 `EncodedImageError::SizeOverflow`；超过 `max_raster_groups` 返回 `TooManyGroups`。
    pub(super) fn add_groups(&mut self, count: usize) -> Result<(), EncodedImageError> {
        let total = self
            .total_groups
            .checked_add(count)
            .ok_or(EncodedImageError::SizeOverflow)?;
        if total > self.limits.max_raster_groups() as usize {
            return Err(EncodedImageError::TooManyGroups {
                limit: self.limits.max_raster_groups(),
                actual: total,
            });
        }
        self.total_groups = total;
        Ok(())
    }

    /// 累加静态覆盖与标量语法检查，不重置资源计数器。
    /// DATA 完整性由完整媒体调用方单独调度。
    pub(crate) fn image(&mut self, image: EncodedImageView<'_>) -> Result<(), EncodedImageError> {
        self.add_groups(image.group_count())?;
        self.groups(image.group_source())
    }

    /// 在扫描已校验媒体负载前对其派生的 DATA 大小计费。
    pub(crate) fn data(
        &mut self,
        media: crate::media::MediaPayload<'_>,
        byte_len: u32,
    ) -> Result<(), EncodedImageError> {
        self.spend(u64::from(byte_len))?;
        media.validate_data().map_err(EncodedImageError::Media)
    }

    /// 从覆盖预算中扣除给定工作量。
    ///
    /// # 错误
    /// 预算不足时返回 `EncodedImageError::Coverage`。
    pub(crate) fn spend(&mut self, work: u64) -> Result<(), EncodedImageError> {
        self.budget
            .spend_many(work)
            .map_err(EncodedImageError::Coverage)
    }

    /// 校验分组源中的元数据组表，并对每组解析开销与单元计费。
    ///
    /// # 错误
    /// 传播元数据、覆盖、组/单元上限或编码配置错误。
    pub(super) fn groups(&mut self, source: GroupSource<'_>) -> Result<(), EncodedImageError> {
        let metadata = source.metadata()?;
        metadata.validate_groups(&mut self.budget)?;
        for index in 0..metadata.group_count() {
            let record = metadata.record(index)?;
            self.spend(metadata.resolution_cost(record))?;
            self.group(index, source.resolve_record(index, record)?.0)?;
        }
        Ok(())
    }

    /// 校验原生单元组列表的表面覆盖，并对每个组计费。
    ///
    /// # 错误
    /// 覆盖校验失败或组上限/单元校验失败时返回对应错误。
    pub(crate) fn native_groups(
        &mut self,
        surface: crate::image::SurfaceDescriptor,
        groups: &[UnitGroup<'_>],
    ) -> Result<(), EncodedImageError> {
        surface
            .validate_coverage(groups, &mut self.budget)
            .map_err(EncodedImageError::Coverage)?;
        for (index, &group) in groups.iter().enumerate() {
            self.group(index, group)?;
        }
        Ok(())
    }

    /// 返回已计费的单元总数。
    pub(crate) fn total_units(&self) -> u64 {
        self.total_units
    }

    /// 返回已消耗的工作量（最大工作量减去预算剩余）。
    pub(crate) fn work(&self) -> u64 {
        self.limits.max_raster_work() - self.budget.remaining()
    }

    /// 校验一个组的编码配置并按序对其全部单元计费。
    ///
    /// # 错误
    /// 单元总量超限、配置不支持或单元校验失败时返回错误。
    pub(crate) fn group(
        &mut self,
        index: usize,
        group: UnitGroup<'_>,
    ) -> Result<(), EncodedImageError> {
        self.add_units(group.len() as u64)?;
        let profile = ScalarProfile::new(group.coding(), group.surface().sample_layout()).map_err(
            |error| EncodedImageError::Coding {
                group: index,
                error,
            },
        )?;
        for (ordinal, unit) in group.iter().enumerate() {
            self.unit(index, ordinal, unit, profile)?;
        }
        Ok(())
    }

    /// 累加已接纳的单元总数并校验是否超限。
    ///
    /// # 错误
    /// 计数溢出返回 `EncodedImageError::SizeOverflow`；超过 `max_raster_units` 返回 `TooManyUnits`。
    pub(super) fn add_units(&mut self, count: u64) -> Result<(), EncodedImageError> {
        self.total_units = self
            .total_units
            .checked_add(count)
            .ok_or(EncodedImageError::SizeOverflow)?;
        if self.total_units > u64::from(self.limits.max_raster_units()) {
            return Err(EncodedImageError::TooManyUnits {
                limit: self.limits.max_raster_units(),
                actual: self.total_units,
            });
        }
        Ok(())
    }

    /// 校验单个单元的内存规划、解码尺寸与工作量并记入预算。
    ///
    /// # 错误
    /// 内存规划失败、超出 `max_decoded_bytes`、工作量溢出/超预算或配置规划失败时返回 `EncodedImageError`。
    pub(super) fn unit(
        &mut self,
        index: usize,
        ordinal: usize,
        unit: DecodeUnitRef<'_>,
        profile: ScalarProfile,
    ) -> Result<UnitMemoryPlan, EncodedImageError> {
        let fail = |error| EncodedImageError::Unit {
            group: index,
            ordinal,
            error,
        };
        let memory = unit
            .memory_plan(SurfaceRequirements::new())
            .map_err(|error| fail(UnitDecodeError::Memory(error)))?;
        let size = memory.sample_byte_len();
        if size > self.limits.max_decoded_bytes() {
            return Err(EncodedImageError::DecodedUnitTooLarge {
                group: index,
                ordinal,
                limit: self.limits.max_decoded_bytes(),
                actual: size,
            });
        }
        let profile_work = profile.extra_work(memory).map_err(fail)?;
        let work = (size as u64)
            .checked_add(unit.data().len() as u64)
            .and_then(|work| work.checked_add(profile_work))
            .ok_or(EncodedImageError::SizeOverflow)?;
        self.spend(work)?;
        profile.plan(unit.data(), memory).map_err(fail)?;
        Ok(memory)
    }

    /// 按重放路径的公式对输入、解码字节与配置额外工作量计费。
    ///
    /// # 错误
    /// 计费算术溢出返回 `EncodedImageError::SizeOverflow`，预算不足返回 `Coverage`。
    pub(crate) fn spend_replay(
        &mut self,
        input: usize,
        decoded: usize,
        profile_work: u64,
    ) -> Result<(), EncodedImageError> {
        let work = (input as u64)
            .checked_add(decoded as u64)
            .and_then(|v| v.checked_mul(2))
            .and_then(|v| v.checked_add(decoded as u64))
            .and_then(|v| {
                profile_work
                    .checked_mul(2)
                    .and_then(|extra| v.checked_add(extra))
            })
            .and_then(|v| v.checked_add(1))
            .ok_or(EncodedImageError::SizeOverflow)?;
        self.spend(work)
    }
}

impl EncodedImageView<'_> {
    /// 检查静态组、受支持的标量语法及全部 DATA 完整性。
    ///
    /// 不分配组表或解码样本。解码字节上限适用于单个紧缩单元，而非整幅图像。工作量上限涵盖组解析/覆盖、单元输入与解码字节，以及一次 DATA 校验和扫描。在此预算开始前元数据已完成打开。目标相关的步长、地址与分配要求仍属于独立的解码计划范畴。
    pub fn preflight(self, limits: &PayloadLimits) -> Result<(), EncodedImageError> {
        let mut preflight = Preflight::new(limits, 0)?;
        preflight.image(self)?;
        preflight.data(self.media, self.checksum_bytes)
    }
}
