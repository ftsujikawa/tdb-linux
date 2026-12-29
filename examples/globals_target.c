/*
 * `print`/`set`/条件式からグローバル変数を参照できることを確認するための
 * テスト対象。globals_other.c と一緒にビルドする。
 */
struct Point {
    int x;
    double y;
};

extern int shared_value;  /* 実体は globals_other.c にある。 */
extern int declared_first; /* 宣言と定義が同じファイルにある。 */
int declared_first = 5;

int total = 0;
int shadowed = 100;
unsigned long big = 18446744073709551615UL;
double ratio = 2.5;
struct Point point = {3, 1.5};
struct Point *point_ptr = &point;
int numbers[4] = {10, 20, 30, 40};
char *text = "global";
static int same_name = 1; /* globals_other.c にも同名の変数がある。 */

int other(void);

int add(int shadowed) {
    total += shadowed; /* line in add */
    return total;
}

int use_extern(void) {
    extern int shared_value;
    return shared_value + same_name; /* line in use_extern */
}

int main(void) {
    int i;
    for (i = 1; i <= 5; i++)
        add(i);
    use_extern();
    other();
    return total + declared_first; /* last line */
}
