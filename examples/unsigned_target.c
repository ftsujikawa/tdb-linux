/* 符号なし64ビット整数の表示・比較・演算を確認するためのテスト対象。 */
struct record {
    unsigned long id;
    long delta;
};

int main(void)
{
    unsigned long big = 18446744073709551615UL; /* 2^64 - 1 */
    unsigned long half = 9223372036854775808UL; /* 2^63 */
    unsigned long small = 5;
    long negative = -1;
    int items[2] = {11, 22};
    struct record rec = {big, -2};
    unsigned long visits = half - 1;

    for (int i = 0; i < 3; i++) {
        visits++; /* inspect unsigned values */
    }
    return small == 5 && negative == -1 && items[1] == 22 && rec.id == big ? 0 : 1;
}
