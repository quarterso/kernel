#include "fault_record.h"

#define KF_MAGIC 0x4B464C54u
#define KF_WORDS 17

/* Not cleared by the start-up code: the linker script puts .noinit.kfault outside .data and .bss. */
__attribute__((section(".noinit.kfault"), aligned(32))) volatile uint32_t kf_record[KF_WORDS];

static uint32_t kf_crc(const volatile uint32_t *w, int n)
{
    uint32_t c = 0xFFFFFFFFu;
    for (int i = 0; i < n * 4; i++) {
        c ^= (w[i / 4] >> (8 * (i % 4))) & 0xFFu;
        for (int k = 0; k < 8; k++)
            c = (c >> 1) ^ (0xEDB88320u & (0u - (c & 1u)));
    }
    return ~c;
}

void kf_save(const uint32_t *frame, uint32_t exc_return, uint32_t sp, uint32_t cfsr, uint32_t hfsr, uint32_t mmfar,
             uint32_t bfar)
{
    kf_record[0] = KF_MAGIC;
    for (int i = 0; i < 8; i++)
        kf_record[1 + i] = frame ? frame[i] : 0u;
    kf_record[9] = exc_return;
    kf_record[10] = sp;
    kf_record[11] = cfsr;
    kf_record[12] = hfsr;
    kf_record[13] = mmfar;
    kf_record[14] = bfar;
    kf_record[15] = frame ? 0u : 1u;
    kf_record[16] = kf_crc(kf_record, KF_WORDS - 1);
}

int kf_take(void (*put)(char c))
{
    if (kf_record[0] != KF_MAGIC || kf_record[16] != kf_crc(kf_record, KF_WORDS - 1))
        return 0;
    for (const char *s = "KFAULT1"; *s; s++)
        put(*s);
    for (int i = 0; i < KF_WORDS; i++) {
        put(' ');
        for (int shift = 28; shift >= 0; shift -= 4)
            put("0123456789abcdef"[(kf_record[i] >> shift) & 0xFu]);
    }
    put('\n');
    kf_record[0] = 0;
    return 1;
}
