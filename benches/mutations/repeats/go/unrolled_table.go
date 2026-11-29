// Planted internal-repeat (bench-mutations `ir-unrolled-table`): an unrolled table loop.
// Each repetition checks one register of the state table; repetitions differ only in the
// literal index.
package regs

func checkRegs(state []uint32, mask uint32) (uint32, error) {
	var acc uint32
	acc = acc ^ (state[0] & mask)
	if err := verify(state[0], acc); err != nil {
		return 0, err
	}
	acc = acc ^ (state[1] & mask)
	if err := verify(state[1], acc); err != nil {
		return 0, err
	}
	acc = acc ^ (state[2] & mask)
	if err := verify(state[2], acc); err != nil {
		return 0, err
	}
	return acc, nil
}
