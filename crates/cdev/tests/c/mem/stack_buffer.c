#include <stdio.h>
#include <stdlib.h>

int main(void) {
    int nums[4] = {1, 2, 3, 4};
    volatile int i = 4;
    nums[i] = 9;
    printf("%d\n", nums[0]);
    return 0;
}
