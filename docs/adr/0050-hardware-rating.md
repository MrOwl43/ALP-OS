<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0050 — Hardware rating 1 to 10

- **Status:** Proposed 2026-12-21 (formula); labels, threshold and search levels decided by the owner
- **Date:** 2026-12-21

## Context

The 0.3 first screen (demo 0.27, S1) shows "Hardware rating N / 10" with a chip, and a rating
below 2 means "we recommend not installing here" (the person may still go on). The rating also
chooses the local photo-search model. The owner decided on 2026-12-21: ratings 2-3 get no smart
search, 4-6 a small model, 7-10 a medium model, and no large model yet. The demo does not say
how the number is computed.

## Decision

`alp_hw::rating::rate(&HwReport)`, pure, from facts the inspection already reads:

1. **1 (Not recommended)** when the processor lacks x86-64-v2 (SSE4.2, POPCNT and the rest;
   about 2009 or older) or memory is under 2 GB.
2. Otherwise **2 + memory + threads + AVX2 + SSD**, at most 10:
   - memory: under 4 GB 0, 4-7 GB 1, 8-15 GB 2, 16 GB or more 3 (the kernel's total counts
     from 3.5, 7.5 and 15 GB);
   - processor threads: up to 2 → 0, 3-4 → 1, 5-8 → 2, more → 3;
   - AVX2 (about 2013 or newer; the search models need it to be fast): 1;
   - a built-in SSD (not USB, not removable): 1.
3. Labels as in the demo: 1 Not recommended, 2-5 Good, 6-8 Excellent, 9-10 Perfect.

Examples: 2011 laptop (4 threads, 4 GB, hard disk) = 4; 2020 laptop (8 threads, 16 GB, SSD) = 9;
desktop (16 threads, 32 GB, SSD) = 10; mini PC (4 threads, 8 GB, SSD) = 7.

## Consequences

- No benchmark runs: the rating is instant and the same on every start.
- The weights are a first proposal. They change in this module and its table test only; the
  screen and the search choice read the result.
- A 2011 laptop rates 4 (Good, small search), not 1 as in one demo example: ALP-OS runs well
  there as an archive; only a processor without x86-64-v2 or under 2 GB memory is "too old".
- Memory is what the computer reports: memory taken by built-in graphics can put a "2 GB" or
  "4 GB" machine just under a step (1.8 GB and 3.5 GB cut-offs). Built-in eMMC storage and
  virtual disks count as an SSD. A VM on QEMU's default `qemu64` processor (no x86-64-v2) rates 1.
