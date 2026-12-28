/* 先頭から16MiBを超える位置の要素を参照するためのテスト対象。 */
#define COUNT 8000000 /* int で約30.5MiB */

int main(void)
{
    static int values[COUNT];
    int *ptr = values;

    values[4194303] = 5; /* 16MiB の直前 */
    values[4194304] = 6; /* ちょうど16MiB */
    values[COUNT - 1] = 7;
    return ptr[COUNT - 1] == 42 ? 0 : 1; /* inspect large array */
}
