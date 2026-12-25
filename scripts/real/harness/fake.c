/* SPDX-License-Identifier: GPL-2.0 */
/* A program in bcw.exe's place that says its version and then crashes, or with -DHANG hangs, whatever it is asked:
 * for check-run-all.sh, and for the kit's run in the VM (docs/agents/plan-alpha-kit.md, B4).
 * x86_64-w64-mingw32-gcc [-DHANG] -o fake.exe fake.c */
#include <stdio.h>
#include <string.h>
#include <windows.h>

int main(int argc, char **argv)
{
	if (argc == 2 && !strcmp(argv[1], "version")) {
		puts("bcw 0.0.0 (a stand-in that fails, for the test of the kit)");
		return 0;
	}
#ifdef HANG
	Sleep(INFINITE);
#else
	*(volatile int *)0 = 1;
#endif
	return 0;
}
