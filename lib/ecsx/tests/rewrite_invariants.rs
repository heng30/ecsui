use ecsx::{
    ChunkId, ChunkType, Document, PrimaryHints, Reader,
    extension::{Critical, Extension, Policy, Relocation, ReservedFlags},
};

#[derive(Clone, Debug, Eq, PartialEq)]
struct ExpectedChunk {
    id: ChunkId,
    chunk_type: ChunkType,
    payload: Vec<u8>,
}

/// 构造允许假定可重定位、并要求推断关键语义与保留位策略的默认策略。
///
/// # 返回值
/// 带有 `AssumeRelocatable`、`Critical::Infer` 与 `ReservedFlags::Reject` 的 `Policy`。
const fn relocatable_policy() -> Policy {
    Policy {
        relocation: Relocation::AssumeRelocatable,
        critical_semantics: Critical::Infer,
        reserved_flag_bits: ReservedFlags::Reject,
    }
}

/// 用线性同余公式推进伪随机状态并返回新状态值。
///
/// # 参数
/// - `state`: 可变的 32 位伪随机状态，调用后会被更新。
///
/// # 返回值
/// 更新后的 32 位状态值。
fn next_random(state: &mut u32) -> u32 {
    *state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    *state
}

/// 从伪随机状态生成指定长度的确定性负载字节。
///
/// # 参数
/// - `state`: 可变的 32 位伪随机状态，每生成一个字节就推进一次。
/// - `len`: 要生成的字节数。
///
/// # 返回值
/// 长度为 `len` 的伪随机字节向量。
fn generated_payload(state: &mut u32, len: usize) -> Vec<u8> {
    (0..len)
        .map(|_| next_random(state).to_le_bytes()[2])
        .collect()
}

/// 验证生成的原始块序列在多次重写中结果确定，且重新打开后每个负载都保持不变。
#[test]
fn generated_raw_sequences_rewrite_deterministically_and_reopen_every_payload() {
    for seed in 0..128u32 {
        let mut state = seed ^ 0x9e37_79b9;
        let count = (next_random(&mut state) as usize % 15) + 1;
        let mut document = Document::new();
        let mut expected = Vec::with_capacity(count);

        for index in 0..count {
            let chunk_type = ChunkType::new(0x8000 + index as u16).unwrap();
            let payload_len = next_random(&mut state) as usize % 33;
            let payload = generated_payload(&mut state, payload_len);
            let id = document
                .push_extension(
                    Extension::owned(chunk_type, payload.clone()).with_policy(relocatable_policy()),
                )
                .unwrap();
            expected.push(ExpectedChunk {
                id,
                chunk_type,
                payload,
            });
        }

        if expected.len() > 1 {
            let moved = expected.pop().unwrap();
            document.move_before(moved.id, expected[0].id).unwrap();
            expected.insert(0, moved);
        }
        if expected.len() > 2 {
            let removed = expected.remove(1);
            document.remove(removed.id).unwrap();
        }
        let replacement = generated_payload(&mut state, 19);
        document
            .get_mut(expected[0].id)
            .unwrap()
            .replace_extension(
                Extension::owned(expected[0].chunk_type, replacement.clone())
                    .with_policy(relocatable_policy()),
            )
            .unwrap();
        expected[0].payload = replacement;

        let primary = expected.last().unwrap();
        let hints = PrimaryHints::new(ecsx::image::SampleLayout::NONE, seed + 1, count as u32, 0);
        document.set_primary_with_hints(primary.id, hints).unwrap();

        let first = document.encode(&Default::default()).unwrap();
        let second = document.encode(&Default::default()).unwrap();
        assert_eq!(first, second, "seed {seed}");

        let reader = Reader::open(&first).unwrap();
        assert_eq!(reader.primary_hints(), hints, "seed {seed}");
        assert_eq!(
            reader.primary().unwrap().unwrap().chunk_type(),
            primary.chunk_type,
            "seed {seed}"
        );
        assert!(
            reader
                .chunks()
                .zip(expected.iter())
                .all(|(actual, expected)| {
                    actual.chunk_type() == expected.chunk_type
                        && actual.payload() == expected.payload
                })
        );
    }
}
