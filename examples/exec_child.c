/* `exec_target` が `exec` で置き換えるプログラム。終了コードは6。 */
static int bump(int a) {
    return a + 1;
}

int main(void) {
    int i;
    int a = 0;
    for (i = 0; i < 3; i++)
        a = bump(a);
    return a + 3;
}
