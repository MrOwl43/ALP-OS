/* SPDX-License-Identifier: AGPL-3.0-or-later
 *
 * Windows that belong to another window, for cage 0.2.0 (ADR 0085).
 *
 * A Wayland window waits for the screen program's first answer before it
 * shows. cage 0.2.0 gives that answer only to main windows: for a window with
 * a parent it works out the place (view_position in cage's view.c) and sends
 * nothing. GNOME's Files asks "Permanently delete?" in such a window, which
 * then stays invisible while the file manager waits for it for ever.
 *
 * This library is loaded into cage (LD_PRELOAD in alp-screen.service). It
 * stands in front of the wlroots call with which cage asks such a window's
 * size at that moment, and has wlroots send the answer. A second answer does
 * no harm, so a later cage that sends its own keeps working.
 */
#define _GNU_SOURCE
#define WLR_USE_UNSTABLE
#include <dlfcn.h>
#include <wlr/types/wlr_xdg_shell.h>

/* Weak: if it were ever missing, cage still starts. */
#pragma weak wlr_xdg_surface_schedule_configure

void wlr_xdg_surface_get_geometry(struct wlr_xdg_surface *surface, struct wlr_box *box)
{
	static void (*real)(struct wlr_xdg_surface *, struct wlr_box *);

	if (!real)
		*(void **)&real = dlsym(RTLD_NEXT, "wlr_xdg_surface_get_geometry");
	if (real)
		real(surface, box);
	else
		*box = (struct wlr_box){0};
	if (surface->initial_commit && surface->role == WLR_XDG_SURFACE_ROLE_TOPLEVEL &&
	    wlr_xdg_surface_schedule_configure)
		wlr_xdg_surface_schedule_configure(surface);
}
