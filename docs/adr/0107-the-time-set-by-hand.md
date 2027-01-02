# 0107 — The time set by hand

- **Status:** accepted
- **Date:** 2027-01-02
- **Spec reference:** blocks 6 and 7

## Context

The setup used to ask which of two times is right when the computer's clock and the time zone did not fit.
Demo 0.70 has no such question. It shows the time, where it comes from, and a button "Change the time".

## Decision

1. `POST live/clock/hand` with `{"at": seconds}` sets the time, and with `{"at": null}` goes back to the internet.
   It needs the same right as the time zone: open before the setup is done, a signed-in screen afterwards.
2. A time set by hand stops the time service. What is kept, with the archive's other clock settings, is how far
   this time is from the computer's own clock, so that a start without a network has it too.
3. Only a time from the day the system was built, and no further ahead than a kept time is believed, is taken.
4. The computer's own clock is never written. After a restart with internet the time comes from the internet again.

## Consequences

- A time that is far wrong makes safe connections fail, for example a download. The existing message about the
  clock is shown then.
- A time set far ahead can let a clean-up that waits for a date run early. The page shows that the time was set by
  hand, and "Set by the internet" is one press away.
