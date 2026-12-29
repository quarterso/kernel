#pragma once
typedef unsigned int u32;
typedef unsigned char u8;
u32 checksum(const u8 *p, u32 n);
u32 average(const u32 *p, u32 n);
void sensor_step(void);
u32 sensor_value(void);
void radio_send(const u8 *p, u32 n);
