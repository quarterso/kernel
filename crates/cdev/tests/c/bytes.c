#include <stdio.h>
#include <string.h>
#include <sys/mman.h>

unsigned char pattern[16] = {0xde, 0xad, 0xbe, 0xef, 'H', 'i', '!', 0x00, 0x01, 0x7f, 0x80, 0xff, 0x20, 0x41, 0x7e, 0x0a};

/* Each call adds one, so a call that ran shows at the end. */
int bumped;
int bump(void) {
    bumped += 1;
    return bumped;
}
int (*through)(void) = bump;

/* Values that are no address, or are one under another name. */
double whole = 2.0;
typedef float float32_t;
float32_t gain = 25.0f;
typedef char *text;
text said = "abc";
int grid[4][4] = {{1, 2, 3, 4}, {5, 6, 7, 8}, {9, 10, 11, 12}, {13, 14, 15, 16}};
typedef unsigned char row_t[4];
row_t row = {1, 2, 3, 4};

int twice(int x) {
    int y = x * 2; /* in twice */
    return y;
}

int main(int argc, char **argv) {
    (void)argv;
    unsigned char buf[16];
    memcpy(buf, pattern, sizeof buf);
    /* Two pages, and the second given back, so that nothing can be read right after the first. */
    char *two = mmap(NULL, 8192, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    munmap(two + 4096, 4096);
    char *edge = two + 4096 - 8;
    memcpy(edge, "EDGE1234", 8);
    int a = argc + 4;
    int r = a * 3; /* registers */
    buf[2] = 0x42; /* a byte */
    printf("%d %d %p\n", r, buf[2], (void *)edge); /* the end */
    int t = twice(r); /* a call */
    t = twice(t); /* again */
    printf("bumped %d twice %d\n", bumped, t); /* after */
    return 0;
}
