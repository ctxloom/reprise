fun normalizeReadings(values: List<Double>, limit: Double): List<Double> {
    val cleaned = mutableListOf<Double>()
    for (v in values) {
        if (v > limit) {
            cleaned.add(limit)
        } else if (v < 0.0) {
            cleaned.add(0.0)
        } else {
            cleaned.add(v)
        }
    }
    var total = 0.0
    for (c in cleaned) {
        total = total + c
    }
    if (total > 500.0) {
        cleaned.add(total / 2.0)
    }
    return cleaned
}
