/*
 * `watch` を設定した後に作られたスレッドと子プロセスからの書き込みでも
 * 停止することを確認するためのテスト対象。
 */
#include <pthread.h>
#include <stdio.h>
#include <sys/wait.h>
#include <unistd.h>

volatile int shared;

void *writer(void *arg) {
    shared = (int)(long)arg; /* thread write */
    return NULL;
}

int main(void) {
    puts("ready"); /* before threads */
    for (long i = 1; i <= 4; i++) {
        pthread_t thread;
        pthread_create(&thread, NULL, writer, (void *)i);
        pthread_join(thread, NULL);
    }
    pid_t child = fork(); /* before fork */
    if (child == 0) {
        shared = 5; /* child write */
        _exit(0);
    }
    waitpid(child, NULL, 0);
    return shared == 4 ? 0 : 1;
}
