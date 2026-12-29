/*
 * `fork` した子、またはプログラム自身が `exec` で別のプログラムに置き換わる
 * 場合の動作を確認するためのテスト対象。
 * 引数: 置き換えるプログラムのパス(exec_child)と、省略可能な `self`
 * (指定すると、fork せずに main 自身が exec する)。
 */
#include <stdio.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

static int helper(int a) {
    return a + 1; /* helper line */
}

int work(int a) {
    int i;
    for (i = 0; i < 3; i++)
        a = helper(a);
    return a;
}

int main(int argc, char **argv) {
    const char *replacement = argv[1];
    int status = 0;
    pid_t child;
    if (argc > 2 && !strcmp(argv[2], "self"))
        execl(replacement, replacement, NULL); /* self exec line */
    child = fork(); /* fork line */
    if (child == 0) {
        execl(replacement, replacement, NULL); /* child exec line */
        _exit(9);
    }
    waitpid(child, &status, 0); /* wait line */
    return WEXITSTATUS(status) + work(1);
}
