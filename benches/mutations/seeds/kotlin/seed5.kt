fun normalizeReadings(values: List<Double>, limit: Double): List<Double> {
    val cleaned = mutableListOf<Double>()
    for (v in values) {
        recordReading(cleaned, v, limit)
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
