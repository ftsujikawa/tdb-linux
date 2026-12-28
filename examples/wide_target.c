/* 8バイトを超える数値型の表示と代入を確認するためのテスト対象。 */
struct wide {
    int before;
    long double value;
    int after;
};

int main(void)
{
    long double positive = 1.5L;
    long double negative = -0.1L;
    long double huge = 1e4000L;
    long double array[2] = {2.25L, -8.0L};
    long double *ptr = array;
    struct wide item = {11, 3.5L, 22};
    __int128 integer = -3;
    unsigned __int128 above_64_bits = ((unsigned __int128)1 << 64) + 7;
    _Float128 quad = 1.5F128;

    int changed = positive == -2.5L; /* inspect wide values */
    changed += array[1] == 0.1 && item.value == 1.0L && negative == 6.0L;
    changed += item.before == 11 && item.after == 22 && array[0] == 2.25L;
    changed += integer == -3 && above_64_bits >> 64 == 1 && quad == 1.5F128;
    return changed == 4 && huge > 1e3999L && ptr == array ? 0 : 1;
}
