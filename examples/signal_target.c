/*
 * 停止の原因になったシグナルが、再開時に対象へ届くことを確認するための
 * テスト対象。引数で動作を選ぶ。終了コードはハンドラが呼ばれた回数。
 */
#include <pthread.h>
#include <signal.h>
#include <stdlib.h>
#include <string.h>
#include <sys/time.h>
#include <unistd.h>

volatile sig_atomic_t handled;
__thread int own_signal;
volatile int wrong_thread;

void on_signal(int number) {
    handled++; /* line in handler */
}

void on_thread_signal(int number) {
    if (number != own_signal)
        wrong_thread = 1;
    __sync_fetch_and_add(&handled, 1);
}

int raise_twice(int number) {
    raise(number); /* first raise */
    raise(number); /* second raise */
    return handled; /* after raises */
}

int crash(void) {
    __asm__ volatile("movl $1, 0"); /* crash here */
    return 0;
}

void *raiser(void *arg) {
    own_signal = *(int *)arg;
    raise(own_signal);
    return NULL;
}

int threads(void) {
    int numbers[2] = {SIGUSR1, SIGUSR2};
    pthread_t thread[2];
    int i;
    signal(SIGUSR1, on_thread_signal);
    signal(SIGUSR2, on_thread_signal);
    for (i = 0; i < 2; i++)
        pthread_create(&thread[i], NULL, raiser, &numbers[i]);
    for (i = 0; i < 2; i++)
        pthread_join(thread[i], NULL); /* line of join in threads */
    return wrong_thread ? 99 : handled;
}

void *sleeper(void *arg) {
    for (;;)
        sleep(1);
    return arg;
}

/* glibc は、取り消しにリアルタイムシグナルを使う。 */
int cancel(void) {
    pthread_t thread;
    void *result = NULL;
    pthread_create(&thread, NULL, sleeper, NULL);
    pthread_cancel(thread);        /* line of cancel */
    pthread_join(thread, &result); /* line of join */
    return result == PTHREAD_CANCELED ? 7 : 8;
}

int *pointer;

int dereference(void) {
    int value = 6;
    int *fixed = &value;
    value = *pointer; /* null dereference */
    return value + (fixed != NULL);
}

/* 1ミリ秒ごとに `SIGALRM` を受けながら計算する。 */
int timer(void) {
    struct itimerval interval = {{0, 1000}, {0, 1000}};
    volatile long sum = 0;
    int i;
    signal(SIGALRM, on_signal);
    setitimer(ITIMER_REAL, &interval, NULL);
    for (i = 0; i < 100000; i++)
        sum += i; /* line in loop */
    while (handled < 3)
        usleep(1000);
    return 9; /* end of timer */
}

int main(int argc, char **argv) {
    const char *mode = argc > 1 ? argv[1] : "";
    if (!strcmp(mode, "handler")) {
        signal(SIGUSR1, on_signal);
        return raise_twice(SIGUSR1);
    }
    if (!strcmp(mode, "realtime")) {
        signal(SIGRTMIN, on_signal);
        return raise_twice(SIGRTMIN);
    }
    if (!strcmp(mode, "tstp-handler")) {
        signal(SIGTSTP, on_signal);
        return raise_twice(SIGTSTP);
    }
    if (!strcmp(mode, "tstp"))
        return raise_twice(SIGTSTP);
    if (!strcmp(mode, "int"))
        return raise_twice(SIGINT);
    if (!strcmp(mode, "default"))
        return raise_twice(SIGUSR1);
    if (!strcmp(mode, "threads"))
        return threads();
    if (!strcmp(mode, "null"))
        return dereference();
    if (!strcmp(mode, "timer"))
        return timer();
    if (!strcmp(mode, "cancel"))
        return cancel();
    return crash();
}
