#include "board.h"
#include "spi.h"

/* ICM-20602: the gyroscope and accelerometer. */
#define ICM20602_WHO_AM_I 0x75
#define ICM20602_ID       0x12
#define SAMPLE_HZ         4000

int imu_start(void) {
    spi_select(PIN_IMU_CS);
    return spi_read(ICM20602_WHO_AM_I) == ICM20602_ID;
}

int imu_rate(void) {
    return SAMPLE_HZ;
}
