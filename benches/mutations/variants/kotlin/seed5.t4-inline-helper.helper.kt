fun clampReading(value: Double, limit: Double): Double {
    if (value > limit) {
        return limit
    } else if (value < 0.0) {
        return 0.0
    } else {
        return value
    }
}
