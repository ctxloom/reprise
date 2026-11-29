# Planted internal-repeat (bench-mutations `ir-unrolled-table`): an unrolled table loop.
# Each repetition folds one row of the table into the running totals; repetitions differ
# only in the literal row index.
def fold_rows(table, weights):
    total = 0
    peak = 0
    row = table[0]
    total = total + row.count * weights[0]
    peak = max(peak, row.count)
    row = table[1]
    total = total + row.count * weights[1]
    peak = max(peak, row.count)
    row = table[2]
    total = total + row.count * weights[2]
    peak = max(peak, row.count)
    return total, peak
