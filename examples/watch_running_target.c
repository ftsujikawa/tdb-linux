/*
 * `watch`/`delete` を実行した時点で既に動いているスレッドにも、変更が
 * 反映されることを確認するためのテスト対象。
 */
#include <pthread.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

#define WRITERS 3

volatile int shared;
volatile int turn;
volatile int ticks;
pthread_barrier_t ready;

void tick(void) {
    ticks++; /* tick body */
}

/* 順番が来るまで動き続け、1回ずつ書き込む。 */
void *writer(void *arg) {
    int id = (int)(long)arg;
    pthread_barrier_wait(&ready);
    while (turn != id) {
        usleep(50);
        tick();
    }
    shared = id; /* writer body */
    turn = id + 1;
    return NULL;
}

void start(void) {
    turn = 1; /* writers are running */
}

void *lone(void *arg) {
    usleep(50000); /* メインスレッドが先に終わるのを待つ。 */
    shared = 10;   /* lone body */
    shared = 20;
    return arg;
}

int main(int argc, char **argv) {
    pthread_t threads[WRITERS];
    if (argc > 1 && !strcmp(argv[1], "leader")) {
        pthread_create(&threads[0], NULL, lone, NULL);
        pthread_exit(NULL);
    }
    pthread_barrier_init(&ready, NULL, WRITERS + 1);
    for (long i = 0; i < WRITERS; i++)
        pthread_create(&threads[i], NULL, writer, (void *)(i + 1));
    pthread_barrier_wait(&ready);
    start();
    for (int i = 0; i < WRITERS; i++)
        pthread_join(threads[i], NULL);
    return shared == WRITERS ? 0 : 1;
}
