// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
/* Talks to its console directly; Wine's cmd.exe cannot run inside a pseudo console. */
#include <windows.h>
#include <stdio.h>
#include <string.h>
int main(void) {
    HANDLE in = CreateFileA("CONIN$", GENERIC_READ | GENERIC_WRITE, 3, 0, OPEN_EXISTING, 0, 0);
    HANDLE out = CreateFileA("CONOUT$", GENERIC_READ | GENERIC_WRITE, 3, 0, OPEN_EXISTING, 0, 0);
    char b[200], r[300]; DWORD n = 0, w; CONSOLE_SCREEN_BUFFER_INFO i;
    WriteConsoleA(out, "ready>", 6, &w, 0);
    ReadConsoleA(in, b, 100, &n, 0);
    while (n && (b[n - 1] == '\r' || b[n - 1] == '\n')) n--;
    b[n] = 0;
    GetConsoleScreenBufferInfo(out, &i);
    sprintf(r, "got[%s]width[%d]", b, i.srWindow.Right - i.srWindow.Left + 1);
    WriteConsoleA(out, r, strlen(r), &w, 0);
    return 7;
}
