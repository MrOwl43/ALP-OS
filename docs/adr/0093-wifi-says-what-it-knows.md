# 0093 — Wi-Fi: three ways to sign in, and no blame on the password without a reason

- **Status:** accepted
- **Date:** 2026-12-26
- **Spec reference:** block 9; extends ADR 0027

## Context

Field report on 0.3.5: a 2.4 GHz network is refused with "the network did not
accept this password", while the same router's 5 GHz network, with the same
password and the same security setting (WPA2, and WPA2/WPA3 mixed), is joined.
An old computer without 5 GHz never gets on.

Every failed join ended in that sentence: alpd only looked at iwd's state
("disconnected"), which is the same for a wrong password, for a network that
never answered, and for a computer and a router that do not understand each
other. iwd's answer to `connect` was thrown away, and the reason stood only in
its journal. The cause on that router is **not known**: the report had no log.

Even iwd cannot always tell. A wrong WPA2 password and sign-in messages that
get lost both end as reason 15 (time ran out in the four-message sign-in).

## Decision

1. The end of each try is read from iwd's answer and from the `event:` lines
   it logged during that try, and written to alpd's log with the way that was
   used and the driver. No network name, no password.
2. Three ways are tried, each once: iwd's own choice; WPA2 only (ADR 0027);
   and the oldest WPA2: `ManagementFrameProtection=0` and `ForcePae=<driver>`.
   Both are iwd's own settings for this kind of trouble (iwd.config(5)). They
   are only changed after the earlier ways failed, and the way that joins is
   kept, as before.
3. The password is only named when a try got as far as the password, and then
   as one of two possibilities. When none did, the screen says that the
   password was not checked (`wifi.no_answer`).
4. A network that is missing from one search is searched for once more.

5. When nothing joins, the diagnosis file is saved on ALP-REPORT by itself, as after
   a failed archive job; setup has no page to save it from. As in every diagnosis file, iwd's own
   lines there name networks and the kernel's lines name the router's hardware address; no password is in them.

## Consequences

- A wrong password takes one more try and iwd restart to be reported.
- The oldest way gives up protected management frames for this computer: someone
  nearby can cut its Wi-Fi off, but cannot read it. Most WPA2 home networks work
  this way. The security note of ADR 0027 applies.
- Whether the oldest way joins the reported network is only shown by that
  computer and router. If it does not, the saved report now has the reason.

## Addition, 2026-12-27

On 0.3.6 the 2.4 GHz network of the report still does not join, and the screen
says `wifi.no_answer`. The cause is still **not known**; reading iwd 3.10's (the image has 3.8)
source showed that this sentence was not always true:

- iwd writes `connect-failed, reason: N` only when the four-message sign-in
  broke off, after the router had let the computer in. Only five numbers were
  counted as "at the password"; now every reason is.
- iwd goes through all radios of a network in one try. Only the last event was
  read, so a second radio that did not answer hid a first one that got to the
  password. Now one that got there is enough.
- A router that hangs up during the sign-in (`disconnect-info`) with one of the
  sign-in reasons counts as "at the password" too.

The saved report now also has the channel rules in force and, for the radios
that were tried, the channel, signal, rates and security. `iw` was added to the
image for this: iwd does not log them. Other networks, the network's name and
the router's serial number are left out of that part.

Looked at and ruled out: the rate error of older Intel chips on 2.4 GHz
(CVE-2026-64176). Debian's tracker lists the kernel of this release as not affected.

The reports of a computer that failed showed something else: in all of its
tries iwd was never asked to join. The network was in the list on the screen,
and then `iwctl station connect <name>` answered that there is none of that
name. The names came from iwctl's table, which fills them up with spaces, and
ALP-OS cut those off: a name that itself ends in a space lost it. Tried with
the real iwctl and a stand-in for iwd: the shortened name fails in the same
way, the whole one joins. The reports have no names, so that this **was** the
cause there is likely and not proven; only that computer can show it.

- The networks now come from iwd itself (`busctl --json=short`,
  `GetManagedObjects`), with their exact names, and are joined by their own
  object. No table is read any more to join one.
- A network that is not found is searched three more times. If it stays away,
  the screen says `wifi.not_found` and never speaks of the password. The other
  ways to sign in are not tried then.
- The log says how many networks there were, and whether one differs only in
  spaces, letter size or security, without any name.
