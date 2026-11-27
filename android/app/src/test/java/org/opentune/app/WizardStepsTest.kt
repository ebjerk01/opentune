package org.opentune.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** The same cases as the Rust `steps_advance_reach_and_go_stale` test. */
class WizardStepsTest {
    @Test
    fun stepsAdvanceReachAndGoStale() {
        var s = WizardSteps()
        assertTrue(s.reachable(0))
        assertFalse(s.reachable(1))
        s = s.goTo(2)
        assertEquals("an unreached step cannot be opened", 0, s.current)
        s = s.advance(4).advance(4)
        assertEquals(WizardSteps(current = 2, done = 2), s)
        s = s.goTo(0)
        assertEquals("going back keeps progress", WizardSteps(current = 0, done = 2), s)
        s = s.goTo(2).advance(4).advance(4)
        assertEquals("the last step is the ceiling", WizardSteps(current = 3, done = 3), s)
        s = s.resetFrom(1)
        assertEquals(WizardSteps(current = 1, done = 1), s)
    }

    @Test
    fun aNegativeStepIsNeverReachable() {
        assertFalse(WizardSteps().reachable(-1))
        assertEquals(WizardSteps(), WizardSteps().goTo(-1))
    }
}
