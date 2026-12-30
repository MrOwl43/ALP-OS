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
 *
 * It also leaves the file window-gone in its home when its last window is
 * gone, so that alpd can say "Saving your changes" at once.
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>

static char mark[256];
static void *(*windows)(void *);

static void window_changed(void *app, void *window, void *data)
{
	(void)window;
	(void)data;
	if (windows(app)) {
		unlink(mark);
	} else {
		int f = open(mark, O_CREAT | O_WRONLY | O_CLOEXEC, 0600);

		if (f >= 0)
			close(f);
	}
}

int g_application_run(void *app, int argc, char **argv)
{
	int (*run)(void *, int, char **);
	void (*end_after)(void *, unsigned int);
	unsigned long (*connect)(void *, const char *, void (*)(void), void *, void *, int);
	const char *home = getenv("HOME");

	*(void **)&run = dlsym(RTLD_NEXT, "g_application_run");
	*(void **)&end_after = dlsym(RTLD_NEXT, "g_application_set_inactivity_timeout");
	if (end_after)
		end_after(app, 1000);
	*(void **)&connect = dlsym(RTLD_NEXT, "g_signal_connect_data");
	*(void **)&windows = dlsym(RTLD_NEXT, "gtk_application_get_windows");
	if (connect && windows && home && snprintf(mark, sizeof mark, "%s/window-gone", home) < (int)sizeof mark) {
		connect(app, "window-added", (void (*)(void))window_changed, 0, 0, 0);
		connect(app, "window-removed", (void (*)(void))window_changed, 0, 0, 0);
	}
	return run ? run(app, argc, argv) : 1;
}
