/*
 * tdb が強制終了されたときにデバッグ対象が取り残されないこと
 * (PTRACE_O_EXITKILL)を確認するためのテストプログラム。
 * fork(2) した親子の両方が、終了させられるまで待ち続ける。
 */
#include <stdio.h>
#include <unistd.h>

int main(void) {
    pid_t child = fork();
    if (child > 0) {
        printf("parent=%d child=%d ready\n", (int)getpid(), (int)child);
        fflush(stdout);
    }
    while (1) {
        pause();
    }
}
