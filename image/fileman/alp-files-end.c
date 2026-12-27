/* SPDX-License-Identifier: AGPL-3.0-or-later
 *
 * GNOME's Files ends when its window closes (ADR 0085).
 *
 * It stays in memory for twelve seconds after its last window (nautilus,
 * nautilus-application.c, "inactivity-timeout"), so that it opens faster the
 * next time. Here the disks are only let go when it has ended, and the person
 * waits for that. This library is loaded into it (LD_PRELOAD in
 * /usr/lib/alp/alp-files) and makes that one second. A copy that still runs
 * keeps the program open as before: the time only starts when nothing does.
 */
#define _GNU_SOURCE
#include <dlfcn.h>

int g_application_run(void *app, int argc, char **argv)
{
	int (*run)(void *, int, char **);
	void (*end_after)(void *, unsigned int);

	*(void **)&run = dlsym(RTLD_NEXT, "g_application_run");
	*(void **)&end_after = dlsym(RTLD_NEXT, "g_application_set_inactivity_timeout");
	if (end_after)
		end_after(app, 1000);
	return run ? run(app, argc, argv) : 1;
}
