/* globals_target.c と一緒にビルドする、もう1つのファイル。 */
int shared_value = 40;
static int same_name = 2;
static int only_in_other = 9;

int other(void) {
    return same_name + only_in_other; /* line in other */
}
