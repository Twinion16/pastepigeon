package com.pastepigeon.app

/**
 * Best-effort, on-device sensitive-content check for the Android scaffold.
 *
 * Mirrors the categories and reason names of `pigeon-core`'s detector so the
 * UI can explain why automatic capture was skipped. This is a temporary Kotlin
 * stand-in: once the Rust core is bound for sync, the shared detector replaces
 * it and the two platforms cannot drift apart.
 *
 * This is a heuristic, not a guarantee. It never leaves the device.
 */
object Sensitive {
    private val jwtRegex = Regex(
        """eyJ[A-Za-z0-9_-]{6,}\.eyJ[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{10,}"""
    )

    private val tokenPrefixRegex = Regex(
        """(?:sk-(?:proj-)?[A-Za-z0-9_-]{20,}|gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|xox[bpoa]-[A-Za-z0-9-]{16,}|glpat-[A-Za-z0-9_-]{16,}|AKIA[0-9A-Z]{16}|AIza[0-9A-Za-z_-]{35,})"""
    )

    private val secretAssignmentRegex = Regex(
        """(?i)\b(?:password|passwd|pwd|secret|api[_-]?key|access[_-]?token|auth[_-]?token|refresh[_-]?token|client[_-]?secret|private[_-]?key)\b\s*[:=]\s*["']?[^\s"']{6,}"""
    )

    private val otpRegex = Regex(
        """(?i)\b(?:otp|one[-\s]?time(?:\s+(?:code|password|passcode))?|verification\s+code|verify\s+code|2fa\s+code|security\s+code|login\s+code)\b[^\d\n]{0,24}\d{4,8}\b"""
    )

    private val cardCandidateRegex = Regex("""\b(?:\d[ -]?){12,18}\d\b""")

    /** Returns the reason labels for which [text] was flagged (empty if none). */
    fun reasons(text: String): List<String> {
        val flagged = mutableListOf<String>()
        if (text.contains("PRIVATE KEY-----") || text.contains("PGP PRIVATE KEY BLOCK")) {
            flagged.add("private_key")
        }
        if (jwtRegex.containsMatchIn(text)) {
            flagged.add("jwt")
        }
        if (tokenPrefixRegex.containsMatchIn(text)) {
            flagged.add("api_token")
        }
        if (secretAssignmentRegex.containsMatchIn(text)) {
            flagged.add("secret_assignment")
        }
        if (otpRegex.containsMatchIn(text)) {
            flagged.add("one_time_code")
        }
        if (cardCandidateRegex.findAll(text).any { luhnValid(it.value) }) {
            flagged.add("payment_card")
        }
        return flagged
    }

    private fun luhnValid(candidate: String): Boolean {
        val digits = candidate.filter { it.isDigit() }
        if (digits.length !in 13..19) return false
        var sum = 0
        var doubleDigit = false
        for (ch in digits.reversed()) {
            var value = ch - '0'
            if (doubleDigit) {
                value *= 2
                if (value > 9) value -= 9
            }
            sum += value
            doubleDigit = !doubleDigit
        }
        return sum % 10 == 0
    }
}
