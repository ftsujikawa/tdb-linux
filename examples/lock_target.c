/*
 * `lock`/`unlock` で保留・再開されるスレッドの動作を確認するための
 * テストプログラム。2つのワーカースレッドがバリアで足並みを揃えてから、
 * それぞれ tick() を ROUNDS 回呼び出す。両スレッドが最後まで正しく
 * 実行された場合だけ終了コード 0 を返す。
 */
#include <pthread.h>
#include <stddef.h>

#define ROUNDS 3

volatile int progress[2];
static pthread_barrier_t ready;

void tick(int id) {
    progress[id]++;
}

static void *worker(void *arg) {
    int id = *(int *)arg;
    pthread_barrier_wait(&ready);
    for (int i = 0; i < ROUNDS; i++) {
        tick(id);
    }
    return NULL;
}

int main(void) {
    pthread_t threads[2];
    int ids[2] = {0, 1};
    pthread_barrier_init(&ready, NULL, 2);
    for (int i = 0; i < 2; i++) {
        pthread_create(&threads[i], NULL, worker, &ids[i]);
    }
    for (int i = 0; i < 2; i++) {
        pthread_join(threads[i], NULL);
    }
    return progress[0] == ROUNDS && progress[1] == ROUNDS ? 0 : 1;
}
