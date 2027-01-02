// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
/* Stands in for Explorer: a window whose drag hands one file to whatever accepts files under the cursor. */
#include <windows.h>
#include <shellapi.h>
#include <shlobj.h>
#include <string.h>
static char *file; static HWND other; static int on;
static LRESULT CALLBACK P(HWND h, UINT m, WPARAM w, LPARAM l) {
    if (m == WM_LBUTTONDOWN) { SetCapture(other); on = 1; }
    if (m == WM_LBUTTONUP && on) {
        POINT p; HWND t; on = 0; ReleaseCapture(); GetCursorPos(&p); t = WindowFromPoint(p);
        if (t && (GetWindowLongA(t, GWL_EXSTYLE) & WS_EX_ACCEPTFILES)) {
            HGLOBAL g = GlobalAlloc(GHND, sizeof(DROPFILES) + strlen(file) + 2);
            DROPFILES *d = GlobalLock(g); d->pFiles = sizeof *d; strcpy((char *)(d + 1), file); GlobalUnlock(g);
            PostMessageA(t, WM_DROPFILES, (WPARAM)g, 0);
        }
    }
    if (m == WM_DESTROY) PostQuitMessage(0);
    return DefWindowProcA(h, m, w, l);
}
int main(int c, char **v) {
    WNDCLASSA k = {0}; MSG m; file = v[1];
    k.lpfnWndProc = P; k.lpszClassName = "DragTest"; k.hbrBackground = (HBRUSH)6; RegisterClassA(&k);
    CreateWindowExA(WS_EX_TOPMOST, "DragTest", "drag", WS_POPUP | WS_VISIBLE, 300, 300, 300, 200, 0, 0, 0, 0);
    other = CreateWindowExA(0, "DragTest", "capture", WS_POPUP, 0, 0, 1, 1, 0, 0, 0, 0);
    while (GetMessageA(&m, 0, 0, 0) > 0) DispatchMessageA(&m);
    return 0;
}
