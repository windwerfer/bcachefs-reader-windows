/* SPDX-License-Identifier: GPL-2.0 */
/* A program in bcw.exe's place that says its version and then crashes, with -DHANG hangs, with -DSAID says that it
 * crashed as bcw does since its reading part is a process of its own, whatever it is asked:
 * for check-run-all.sh, and for the kit's run in the VM (docs/agents/plan-alpha-kit.md, B4).
 * x86_64-w64-mingw32-gcc [-DHANG | -DSAID] -o fake.exe fake.c */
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
#elif defined SAID
	fputs("bcw: The part that reads the disk has stopped unexpectedly. The disk may be damaged.\n", stderr);
	return 6;
#else
	*(volatile int *)0 = 1;
#endif
	return 0;
}
