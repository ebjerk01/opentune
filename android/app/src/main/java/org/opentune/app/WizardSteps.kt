package org.opentune.app

/**
 * Where a guided task is: the step on screen and how far it has got. A step
 * can be opened once every step before it is done. Mirrors the shared Rust
 * logic (`opentune_wizard::guided::Steps`) so the native app and the phone
 * behave the same.
 */
data class WizardSteps(val current: Int = 0, val done: Int = 0) {
    /** Can step [i] be opened? (`0..done` can be revisited.) */
    fun reachable(i: Int): Boolean = i in 0..done

    /** Open step [i] if it is reachable. */
    fun goTo(i: Int): WizardSteps = if (reachable(i)) copy(current = i) else this

    /** Finish the current step and show the next one (of [len] steps). */
    fun advance(len: Int): WizardSteps = copy(
        done = maxOf(done, current + 1).coerceAtMost(len - 1),
        current = (current + 1).coerceAtMost(len - 1),
    )

    /** An input of step [i] changed: the later steps are stale. */
    fun resetFrom(i: Int): WizardSteps = copy(done = minOf(done, i), current = minOf(current, i))
}
