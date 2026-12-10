/* H7 Studio — виртуальная плата: настоящий код прошивки app/ поверх программной модели HAL. */
#ifndef H7_VBOARD_H
#define H7_VBOARD_H
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct {
    uint32_t tick_ms;
    uint8_t  pg14_mode;        /* 0 = LOW (БУ), 1 = HIGH (БЗ), 2 = дребезг */
    uint8_t  leds[3];          /* LD1 зелёный, LD2 синий, LD3 красный */
    uint8_t  bus_dir_write;
    uint16_t bus_data_out;
    uint16_t latched[16];      /* что защёлкнуто по стробу PGn (индекс = номер пина) */
    uint32_t strobes[16];
    uint8_t  last_spi_bus;
    uint8_t  last_spi_len;
    uint8_t  last_spi_tx[16];
    uint32_t spi_le[4];
    uint8_t  dac_rst_active;
    uint8_t  last_uart_rs485_de;
    uint8_t  last_uart_tx_len;
    uint8_t  last_uart_tx[64];
    float    rudat_att_db;
    uint32_t iwdg_kicks;
    uint32_t backup0;
    /* g_board прошивки */
    uint8_t  role, last_role, jumper, jumper_state, raw_level, high_reads, block_id, proto_block_type;
    uint16_t tcp_port;
    uint8_t  ip[4];
    char     reason[64];
} vb_snapshot_t;

#if defined(H7_VBOARD_DLL) && defined(_WIN32)
#define VB_API __declspec(dllexport)
#elif defined(H7_VBOARD_DLL)
#define VB_API __attribute__((visibility("default")))
#else
#define VB_API
#endif

VB_API void   vb_reset(uint8_t pg14_mode, uint32_t now_ms);
VB_API void   vb_set_time(uint32_t now_ms);
VB_API void   vb_step_10ms(void);
VB_API size_t vb_process_frame(const uint8_t *in, size_t in_len, uint8_t *out, size_t out_cap);
VB_API void   vb_snapshot(vb_snapshot_t *out);
VB_API size_t vb_take_log(char *out, size_t cap);
VB_API void   vb_set_temp_c(float c);
VB_API void   vb_set_adc_raw(uint8_t ch, uint16_t raw);
VB_API void   vb_set_pg14_live(uint8_t mode);
VB_API void   vb_external_interrupt(void);
#endif
