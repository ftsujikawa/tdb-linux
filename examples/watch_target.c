/* 1/2/4/8バイトの変数への書き込みを監視するためのテスト対象。 */
#include <stdio.h>

int main(void)
{
    /* volatile なので、隣の変数への書き込みもまとめられずに残る。 */
    volatile short shorts[3] = {1, 2, 3};
    volatile signed char byte = 4;
    volatile short half = 5;
    volatile int word = 6;
    volatile long quad = 7;

    puts("ready"); /* start watching */
    shorts[0] = 100;
    shorts[2] = 300;
    byte = 40;
    half = -50;
    word = 60;
    quad = 70;
    puts("last bytes"); /* start last bytes */
    /* それぞれの変数の最後の1バイトだけを書き換える。 */
    ((volatile char *)&shorts[1])[1] = 1;
    ((volatile char *)&half)[1] = 1;
    ((volatile char *)&word)[3] = 1;
    ((volatile char *)&quad)[7] = 1;
    return 0;
}
