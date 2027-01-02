// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
/* A plain window that reports where it is, and announces moves as Windows does (Wine does not). Usage: zones.exe <title> <x> <y> <w> <h> <file> */
#include <windows.h>
#include <stdio.h>
#include <stdlib.h>
static char *file;
static LRESULT CALLBACK P(HWND h, UINT m, WPARAM w, LPARAM l) {
    if (m == WM_TIMER) {
        RECT r; FILE *f = fopen(file, "w"); GetWindowRect(h, &r);
        if (f) { fprintf(f, "%ld %ld %ld %ld %d", r.left, r.top, r.right, r.bottom, IsZoomed(h)); fclose(f); }
    }
    if (m == WM_ENTERSIZEMOVE) NotifyWinEvent(EVENT_SYSTEM_MOVESIZESTART, h, OBJID_WINDOW, 0);
    if (m == WM_EXITSIZEMOVE) NotifyWinEvent(EVENT_SYSTEM_MOVESIZEEND, h, OBJID_WINDOW, 0);
    if (m == WM_ACTIVATE && w) NotifyWinEvent(EVENT_SYSTEM_FOREGROUND, h, OBJID_WINDOW, 0);
    if (m == WM_DESTROY) PostQuitMessage(0);
    return DefWindowProcA(h, m, w, l);
}
int main(int c, char **v) {
    WNDCLASSA k = {0}; MSG m; HWND h; file = v[6];
    k.lpfnWndProc = P; k.lpszClassName = "ZoneTest"; k.hbrBackground = (HBRUSH)6; RegisterClassA(&k);
    h = CreateWindowA("ZoneTest", v[1], WS_OVERLAPPEDWINDOW | WS_VISIBLE, atoi(v[2]), atoi(v[3]), atoi(v[4]), atoi(v[5]), 0, 0, 0, 0);
    SetTimer(h, 1, 100, 0);
    while (GetMessageA(&m, 0, 0, 0) > 0) { TranslateMessage(&m); DispatchMessageA(&m); }
    return 0;
}
