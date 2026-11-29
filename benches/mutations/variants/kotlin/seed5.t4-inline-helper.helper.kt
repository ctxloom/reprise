fun recordReading(cleaned: MutableList<Double>, v: Double, limit: Double) {
    if (v > limit) {
        cleaned.add(limit)
    } else if (v < 0.0) {
        cleaned.add(0.0)
    } else {
        cleaned.add(v)
    }
}
