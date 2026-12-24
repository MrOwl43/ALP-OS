#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-SCROLL-01: "Reverse scroll direction" (ADR 0074). image/scroll/alp-scroll.c
# loaded in front of a stand-in for libinput: every device that can turn its
# direction gets the kept one, a change counts from the next event, devices
# that cannot are left alone, and started programs do not get the library.
# A real mouse or touchpad is not part of this test.
set -euo pipefail
cd "$(dirname "$0")/../.."
t=$(mktemp -d)
trap 'rm -rf "$t"' EXIT

cat >"$t/fake.c" <<'C'
#include <stddef.h>
struct dev { int can, on, sets; };
struct dev mouse = {1, 0, 0}, keys = {0, 0, 0};
struct ev { struct dev *d; } evs[2] = {{&mouse}, {&keys}};
static int n;
void *libinput_get_event(void *li) { (void)li; return n % 3 == 2 ? (n++, NULL) : &evs[n++ % 3]; }
void *libinput_event_get_device(struct ev *e) { return e->d; }
int libinput_device_config_scroll_has_natural_scroll(struct dev *d) { return d->can; }
int libinput_device_config_scroll_get_natural_scroll_enabled(struct dev *d) { return d->on; }
int libinput_device_config_scroll_set_natural_scroll_enabled(struct dev *d, int on) { d->on = on; d->sets++; return 0; }
C
cat >"$t/main.c" <<'C'
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>
struct dev { int can, on, sets; };
extern struct dev mouse, keys;
void *libinput_get_event(void *);
static void round_(void) { while (libinput_get_event(NULL)) ; }
int main(int c, char **v)
{
	(void)c;
	assert(!getenv("LD_PRELOAD"));
	round_();
	assert(!mouse.on && !mouse.sets);
	fclose(fopen(v[1], "w"));
	round_(); round_();
	assert(mouse.on && mouse.sets == 1);
	unlink(v[1]);
	round_();
	assert(!mouse.on && mouse.sets == 2);
	assert(!keys.sets);
	return system("test -z \"$LD_PRELOAD\"");
}
C
flags=(-std=gnu17 -O2 -Wall -Wextra -Werror)
gcc "${flags[@]}" -shared -fPIC -o "$t/libfake.so" "$t/fake.c"
gcc "${flags[@]}" -shared -fPIC -Wl,-z,now -DALP_SCROLL_FILE="\"$t/on\"" -o "$t/libalp-scroll.so" image/scroll/alp-scroll.c
gcc "${flags[@]}" -o "$t/main" "$t/main.c" -L"$t" -lfake "-Wl,-rpath,$t"
env LD_PRELOAD="$t/libalp-scroll.so" "$t/main" "$t/on"

# Without those calls the program still starts and gets its events.
gcc "${flags[@]}" -shared -fPIC -o "$t/libold.so" -xc - <<<'void *libinput_get_event(void *li) { return li; }'
gcc "${flags[@]}" -o "$t/old" -xc - -L"$t" -lold "-Wl,-rpath,$t" <<<'void *libinput_get_event(void *); int main(void) { int x; return libinput_get_event(&x) != &x; }'
env LD_PRELOAD="$t/libalp-scroll.so" "$t/old"

# The file the library looks for is the one alpd writes.
f=$(sed -n 's/^#define ALP_SCROLL_FILE "\(.*\)"$/\1/p' image/scroll/alp-scroll.c)
grep -qF "\"$f\"" crates/alp-live/src/scroll.rs || { echo "FAIL: alpd writes another file than $f" >&2; exit 1; }
echo "PASS T-SCROLL-01"
