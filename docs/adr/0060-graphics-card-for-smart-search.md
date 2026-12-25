<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0060 — A graphics card for smart search: Vulkan, and NVIDIA's driver installed on the computer

- **Status:** accepted (owner, 2026-12-22: Settings offers to install NVIDIA's or AMD's driver
  when such a card is found, the scan starts only when the card can be used, and this is not
  given up where a card is there; a note may offer it: "a graphics card was found, install
  drivers?"). Not run on a real card yet; see "Not proven".
- **Date:** 2026-12-22
- **Spec reference:** ADR 0056 (smart search), ADR 0042 (drivers installed on the computer),
  ADR 0010 (graphics on Live), ADR 0050 (rating), ADR 0061 (live panel)
- **Changes:** ADR 0056 (its model server can use a card; "nothing is downloaded on the box"
  stays true for the processor's models only); `ort` goes from rc.9 to rc.13 for faces too

## Context

The first look at every photo is the longest work ALP-OS does: days for an archive of terabytes
on the processor. A graphics card can do this work in parallel. The first card to work is
NVIDIA's RTX 3050; other NVIDIA cards and AMD follow the same way.

What stands in the way:

- The system is read-only and checked (dm-verity). A driver is a kernel module, the card's
  firmware and closed libraries; none can be installed the way a normal Linux does it.
- NVIDIA's libraries have their own licence. Accepting it is the person's step.
- Debian's kernel here has no `simpledrm` (ADR 0010): without a real graphics driver there is
  no screen device at all. A driver that fails must not leave the computer without a picture.
- The models of ADR 0056 are int8. Do they gain anything on a card?

## Options considered

**How the models reach the card**

| Way | On the computer | Cards | |
|---|---|---|---|
| CUDA (ONNX Runtime's CUDA part) | about 1.7 GB more: runtime 251 MB, cuBLAS 581, cuDNN 722, cuFFT 201 | NVIDIA only | Rejected: size, three more NVIDIA licences, a second way for AMD |
| ROCm / MIGraphX | several GB | few AMD cards | Rejected |
| **WebGPU part of ONNX Runtime over Vulkan** | 32 MB, in the image (MIT) | every card with a Vulkan driver | **Chosen** |

On a card of NVIDIA, CUDA may be faster than Vulkan. How much is not known here; if the 3050
shows that Vulkan is too slow, CUDA stays possible behind the same screens.

**The models.** With int8 files the main steps (`DynamicQuantizeLinear`, `MatMulInteger`,
`ConvInteger`) have no version for the card and go back to the processor (profiled with a
stand-in of the same shape). So a card needs the 16-bit file of the picture side. The text side
stays int8 on the processor: a search text is short.

**NVIDIA's kernel module**

1. Compile it on the computer (DKMS). Needs a compiler in the image, and loads code nobody
   checked into the kernel. Rejected.
2. Download a compiled one. Same objection, and it breaks at each kernel update. Rejected.
3. `nouveau` with Mesa's NVK (all free). Its firmware for the 3050 is not in Debian's package
   and nobody has shown ONNX Runtime on it. Not for 0.3; worth another look later.
4. **NVIDIA's open modules (MIT and GPL-2.0), compiled into the image** for the image's own
   kernel. They are under dm-verity like all of the system, survive updates because each image
   brings the ones for its kernel, and can be signed for Secure Boot with the image. They work
   with GTX 16, RTX 20 and every later card, so also the 3050. **Chosen.**

## Decision

1. **In the image** (about 60 MB before compression): NVIDIA's open modules 580.196.11
   (`nvidia`, `nvidia-modeset`, `nvidia-drm`), ONNX Runtime 1.27.0 with WebGPU from Microsoft's
   build, the Vulkan loader, and Mesa's driver for AMD. Nothing of NVIDIA's closed software.
2. **On the computer, when a person installs it:** NVIDIA's package of the same version, from
   NVIDIA's address, pinned by SHA-256 (312 MB), and the 16-bit picture model (186 MB small,
   632 MB medium) from the same place as the other models, pinned too. The package is unpacked in
   a sandbox without network; only the libraries Vulkan needs and the card's firmware are
   kept, in `/var/lib/alp/gpu` and `/var/lib/alp/firmware`. An AMD card needs only the model.
3. **The person accepts NVIDIA's licence.** The page says that the driver is NVIDIA's own
   software and that installing means accepting NVIDIA's licence. Password, then the slide.
4. **Which driver a card gets is decided at each start** by `alp-gpu boot`, before the screen.
   udev loads neither, because a card `nouveau` has touched may refuse NVIDIA's driver.
5. **There is always a picture.**
   - Before NVIDIA's driver is loaded, this start is written down. Until somebody signs in at
     the screen, or answers that the picture is right, the next start uses `nouveau` and says
     so. Later, three starts in a row that neither ran for an hour nor were switched off
     properly do the same, so a card that stops the computer during the scan is given up.
   - If the driver does not load, gives no screen device in 15 seconds, or `alp-gpu` itself
     breaks or hangs, `nouveau` is loaded in the same start.
   - When the picture comes from another card, NVIDIA's screen part is not loaded at all.
   - When it comes from this card, the screen is drawn by the processor into plain buffers.
     NVIDIA's own drawing parts are not used for it.
6. **The card is tried before it is used.** One made-up picture goes through the model on the
   card and on the processor. The numbers must agree (cosine 0.999), and the card must be
   faster. Wrong numbers would spoil the index quietly; a slow card is of no use.
7. **The scan waits for the card** (`StartGate`, ADR 0056) while a driver can be installed, is
   being installed, waits for a restart, is checked, or failed. **It never waits without a way
   out:** each of these states offers "Scan with the processor instead", and Home says when the
   card cannot be used. No card, a card that is not supported, or a card slower than the
   processor: the processor scans, as before.
8. If the card stops answering during the scan, or gives numbers that are none, no photo is lost: the
   processor does that one. Then the scan stops and waits as in 7, and Home says that the card
   cannot be used, with "Try again" and the processor one press away.
9. **Updates.** A new image can bring another driver version. ALP-OS then downloads the parts
   that go with it by itself, and asks for a restart. Until then the scan waits.
10. **Files on the open partition are not trusted.** The list of the driver's files with their
    SHA-256 is kept in the encrypted index and compared after each start before anything uses
    them. A changed file: not used, and the driver is offered again.
11. **The model server stays in its sandbox.** With a card it gets the card's devices, the
    driver's folder (read only) and memory that can hold programs. It still has no network but
    this computer's, no photos on disk, no index. NVIDIA's device files belong to its group only.
12. **"Not now"** ends the note for this card. A different card is asked about again. Removing
    the driver counts as "not now".
13. The download, the install and the waiting are on the live panel (ADR 0061).

### Supported cards

| Cards | |
|---|---|
| NVIDIA GTX 16, RTX 20, 30, 40, 50 and their workstation versions | the driver above; the list is `crates/alp-hw/src/nvidia-cards.txt`, made from NVIDIA's own table of this version |
| NVIDIA GTX 10 and 900 | not in 0.3. The same driver version supports them with NVIDIA's **closed** module only, which may not be built into the image without a licence answer (below) |
| Older NVIDIA | no |
| AMD with Vulkan (RADV) | the same way without a driver to install; not tried on a card |
| Intel | not offered |

## Facts for the licence question (no legal opinion)

- NVIDIA's open modules: MIT and GPL-2.0, their texts are in the image.
- NVIDIA's package: "License for customer use of NVIDIA software". It has an exception that
  lets Linux packages be copied and passed on unmodified; it forbids renting and leasing; and it
  says that downloading or using means agreeing. ALP-OS does not pass it on: each computer
  downloads it from NVIDIA after a person agreed.
- ONNX Runtime: MIT. The models: Apache-2.0, as in ADR 0056 (its tokenizer question stays).
- **Open for a lawyer before a device is sold:** may a device that is sold offer this download,
  and is the sentence on the page enough as acceptance? May the closed module (GTX 10 and
  900) be in the image?

## Consequences

- The image grows by about 60 MB before compression (to be measured with the first build).
- The state partition needs about 1.6 GB free during an install, and about 0.6 to 1.1 GB after.
  It has 2 GB on an installed system. **On the USB stick's Live system (256 MB) the install says
  that there is too little room;** the processor scans there.
- Secure Boot: Debian's kernel loads only signed modules when Secure Boot is on. The modules are
  not signed today, as the image itself is not. With Secure Boot on, `nouveau` gives the picture
  and the page says that the driver did not start.
- Numbers from the 16-bit and the int8 file of one model go into the same index. For the
  stand-in they agree; for the real models this is measured in the test task.
- Speed: the photo service sends one photo at a time and the preview is decoded on the
  processor. The card may wait for work. Several at once is a later step.
- Face recognition (ADR 0052) could use the same runtime: its models are 32-bit files, which a
  card can take. Not done: it has its own program, sandbox and check to make.

## Not proven

Checked on a machine without a card: the models' shape on Vulkan with a software card, the
switch back to the processor, every step of the install with made-up packages, the start's
decisions, and the screens. **Not checked, because it needs a card or the real package:**

- NVIDIA's real package: its files' names and sizes, and the unpacking;
- the modules compiled for the image's kernel, and that they load;
- Vulkan with only `nvidia` and `nvidia-modeset` loaded;
- the sandbox with NVIDIA's libraries (the `VERIFY` notes in `/usr/lib/alp/gpu/*.conf`);
- the picture through `nvidia-drm` with the processor drawing, also the gallery's window;
- the speed, for a 3050 and for any AMD card.

The test on a real computer is `docs/qa/0.3-graphics-card-tests.md`.

## Addendum 2026-12-25: GTK draws with Mesa's software driver

With `GSK_RENDERER=cairo` each screen off and on left 12 MB in alp-screen and 4 MB in cage at 1920x1080 for good (measured with
cage 0.2.0 and GTK 4.18.4, 24 times: 136 to 419 MB and 16 to 110 MB). With `GSK_RENDERER=gl LIBGL_ALWAYS_SOFTWARE=1` both stay level
(48 times). It takes about 130 MB more from the start. "Safe graphics" draws this way already. Not tried with a real card.
