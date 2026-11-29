// Planted internal-repeat (bench-mutations `ir-unrolled-table`): an unrolled table loop.
// Each repetition mixes one state word into the accumulator; repetitions differ only in
// the literal index (18 tokens per repetition, the size of the wild w9 true positive).
pub fn mix_rounds(state: &[u64; 4], seed: u64) -> u64 {
    let mut acc = seed;
    acc = acc.rotate_left(7);
    acc ^= mash(state[0], 31);
    acc = acc.rotate_left(7);
    acc ^= mash(state[1], 31);
    acc = acc.rotate_left(7);
    acc ^= mash(state[2], 31);
    acc
}
