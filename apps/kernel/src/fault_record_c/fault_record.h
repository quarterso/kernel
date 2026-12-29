/* Saves the registers of a fault where a reset does not clear them, and prints them after the reboot as one line that
 * `kernel-cli fault-record` reads. Made by `kernel-cli fault-handler`. */
#ifndef FAULT_RECORD_H
#define FAULT_RECORD_H
#include <stdint.h>

/* Fills the record. `frame` is the eight words the core stacked, or null when the stack pointer cannot be read. */
void kf_save(const uint32_t *frame, uint32_t exc_return, uint32_t sp, uint32_t cfsr, uint32_t hfsr, uint32_t mmfar,
             uint32_t bfar);
/* Call once after reset. When a record is there: writes it as one line through `put`, clears it, returns 1. */
int kf_take(void (*put)(char c));

#endif
