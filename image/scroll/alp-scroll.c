/* SPDX-License-Identifier: AGPL-3.0-or-later
 *
 * "Reverse scroll direction" for the whole screen (ADR 0074).
 *
 * libinput can turn the direction round, but only the program that owns the
 * mouse and the touchpad can ask it to, and cage has no setting for that.
 * This library is loaded into cage (LD_PRELOAD in alp-screen.service). It
 * stands in front of one libinput call, and before cage gets an event it
 * gives the event's device the direction alpd keeps: reversed while the
 * file below exists. libinput does the rest.
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdlib.h>
#include <unistd.h>

#ifndef ALP_SCROLL_FILE
#define ALP_SCROLL_FILE "/run/alp/scroll-reversed"
#endif

struct libinput;
struct libinput_event;
struct libinput_device;

/* From libinput, which cage has loaded (libinput.h). Weak: if one were ever
 * missing, cage still starts and only scrolls in the classic direction. */
#pragma weak libinput_event_get_device
#pragma weak libinput_device_config_scroll_has_natural_scroll
#pragma weak libinput_device_config_scroll_get_natural_scroll_enabled
#pragma weak libinput_device_config_scroll_set_natural_scroll_enabled
extern struct libinput_device *libinput_event_get_device(struct libinput_event *);
extern int libinput_device_config_scroll_has_natural_scroll(struct libinput_device *);
extern int libinput_device_config_scroll_get_natural_scroll_enabled(struct libinput_device *);
extern int libinput_device_config_scroll_set_natural_scroll_enabled(struct libinput_device *, int);

/* Only cage itself: not the programs it starts. */
__attribute__((constructor)) static void only_here(void)
{
	unsetenv("LD_PRELOAD");
}

struct libinput_event *libinput_get_event(struct libinput *li)
{
	static struct libinput_event *(*real)(struct libinput *);
	struct libinput_event *event;
	struct libinput_device *device;
	int reversed;

	if (!real)
		*(void **)&real = dlsym(RTLD_NEXT, "libinput_get_event");
	if (!real)
		return NULL;
	event = real(li);
	if (!event || !libinput_event_get_device ||
	    !libinput_device_config_scroll_has_natural_scroll ||
	    !libinput_device_config_scroll_get_natural_scroll_enabled ||
	    !libinput_device_config_scroll_set_natural_scroll_enabled)
		return event;
	/* The first event of every device is "added", so a mouse that is
	 * plugged in later gets the direction too. */
	device = libinput_event_get_device(event);
	if (device && libinput_device_config_scroll_has_natural_scroll(device)) {
		reversed = access(ALP_SCROLL_FILE, F_OK) == 0;
		if (!!libinput_device_config_scroll_get_natural_scroll_enabled(device) != reversed)
			libinput_device_config_scroll_set_natural_scroll_enabled(device, reversed);
	}
	return event;
}
