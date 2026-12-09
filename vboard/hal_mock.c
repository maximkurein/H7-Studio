/*
 * H7 Studio — программная модель HAL (`hw_hal_iface.h`) для виртуальной платы.
 *
 * Поверх неё студия собирает настоящий код прошивки `app/` (dispatch, драйверы, роль по PG14,
 * кодек protobuf), поэтому виртуальная плата отвечает теми же байтами, что и плата.
 * Основа — моки host-тестов прошивки (`tests/host/test_main.c`), плюс снимок состояния для экранов.
 * Все вызовы идут под одним мьютексом со стороны Rust: код прошивки не реентерабелен.
 */
#include "vboard.h"

#include "app_main.h"
#include "board/board_role.h"
#include "common/crc16.h"
#include "dispatch/dispatch.h"
#include "drivers/ds18b20_1wire.h"
#include "drivers/hw_hal_iface.h"
#include "net/tcp_server.h"

#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
    uint32_t tick_ms;
    uint32_t backup_regs[32];
    uint32_t reset_flags;
    uint32_t iwdg_kicks;
    uint8_t  pg14_mode;
    uint32_t pg14_reads;
    bool     leds[3];
    bool     bus_dir_write;
    uint16_t bus_data_out;
    uint16_t bus_data_in;
    uint16_t latched[16];
    uint32_t strobes[16];
    bool     ow_present;
    uint8_t  ow_scratchpad[9];
    size_t   ow_read_bit_idx;
    bool     ow_in_presence;
    uint16_t adc_raw_ch[16];
    uint8_t  last_spi_bus;
    uint8_t  last_spi_tx[16];
    size_t   last_spi_len;
    uint32_t spi_le[4];
    bool     dac_rst_active;
    bool     last_uart_rs485_de;
    char     last_uart_tx[64];
    size_t   last_uart_tx_len;
    float    rudat_att_db;
} vb_hal_t;

static vb_hal_t g;
static char   g_log[16384];
static size_t g_log_len;

static void set_temp_scratchpad(float c) {
    int16_t raw = (int16_t)lroundf(c * 16.0f);
    g.ow_scratchpad[0] = (uint8_t)(raw & 0xFF);
    g.ow_scratchpad[1] = (uint8_t)((raw >> 8) & 0xFF);
    g.ow_scratchpad[2] = 0x4Bu;
    g.ow_scratchpad[3] = 0x46u;
    g.ow_scratchpad[4] = 0x7Fu;
    g.ow_scratchpad[5] = 0xFFu;
    g.ow_scratchpad[6] = 0x0Cu;
    g.ow_scratchpad[7] = 0x10u;
    g.ow_scratchpad[8] = ds18b20_crc8(g.ow_scratchpad, 8u);
}

void vb_reset(uint8_t pg14_mode, uint32_t now_ms) {
    uint32_t backup[32];
    memcpy(backup, g.backup_regs, sizeof(backup)); /* backup-регистры RTC переживают сброс */
    memset(&g, 0, sizeof(g));
    memcpy(g.backup_regs, backup, sizeof(backup));
    g.tick_ms      = now_ms;
    g.pg14_mode    = pg14_mode;
    g.rudat_att_db = 12.5f;
    g.ow_present   = true;
    set_temp_scratchpad(25.5f);
    for (int i = 0; i < 16; ++i) g.adc_raw_ch[i] = (uint16_t)(3723 - i * 10); /* ~3.0 В */
    g.adc_raw_ch[7] = 900u; /* датчик детектора ZX47: 0.90 В → 40 °C */
    g_log_len = 0u;
    (void)app_init_before_kernel();
}

void vb_set_time(uint32_t now_ms) {
    if (now_ms > g.tick_ms) g.tick_ms = now_ms;
}

void vb_step_10ms(void) { app_step_10ms(); }

size_t vb_process_frame(const uint8_t *in, size_t in_len, uint8_t *out, size_t out_cap) {
    return ugctl_tcp_process_frame(in, in_len, out, out_cap);
}

void vb_external_interrupt(void) { ugctl_dispatch_external_interrupt(); }

void vb_set_temp_c(float c) { set_temp_scratchpad(c); }

void vb_set_adc_raw(uint8_t ch, uint16_t raw) {
    if (ch < 16u) g.adc_raw_ch[ch] = raw & 0x0FFFu;
}

void vb_set_pg14_live(uint8_t mode) { g.pg14_mode = mode; }

void vb_snapshot(vb_snapshot_t *o) {
    memset(o, 0, sizeof(*o));
    o->tick_ms       = g.tick_ms;
    o->pg14_mode     = g.pg14_mode;
    for (int i = 0; i < 3; ++i) o->leds[i] = g.leds[i] ? 1u : 0u;
    o->bus_dir_write = g.bus_dir_write ? 1u : 0u;
    o->bus_data_out  = g.bus_data_out;
    memcpy(o->latched, g.latched, sizeof(o->latched));
    memcpy(o->strobes, g.strobes, sizeof(o->strobes));
    o->last_spi_bus  = g.last_spi_bus;
    o->last_spi_len  = (uint8_t)g.last_spi_len;
    memcpy(o->last_spi_tx, g.last_spi_tx, sizeof(o->last_spi_tx));
    memcpy(o->spi_le, g.spi_le, sizeof(o->spi_le));
    o->dac_rst_active     = g.dac_rst_active ? 1u : 0u;
    o->last_uart_rs485_de = g.last_uart_rs485_de ? 1u : 0u;
    o->last_uart_tx_len   = (uint8_t)g.last_uart_tx_len;
    memcpy(o->last_uart_tx, g.last_uart_tx, sizeof(o->last_uart_tx));
    o->rudat_att_db = g.rudat_att_db;
    o->iwdg_kicks   = g.iwdg_kicks;
    o->backup0      = g.backup_regs[0];
    o->role             = (uint8_t)g_board.role;
    o->last_role        = (uint8_t)g_board.last_role;
    o->jumper           = (uint8_t)g_board.jumper;
    o->jumper_state     = (uint8_t)g_board.jumper_state;
    o->raw_level        = g_board.raw_level;
    o->high_reads       = g_board.high_reads;
    o->block_id         = g_board.block_id;
    o->proto_block_type = g_board.proto_block_type;
    o->tcp_port         = g_board.tcp_port;
    memcpy(o->ip, g_board.ip, 4u);
    memcpy(o->reason, g_board.reason, sizeof(o->reason));
    o->reason[sizeof(o->reason) - 1] = '\0';
}

size_t vb_take_log(char *out, size_t cap) {
    size_t n = (g_log_len < cap) ? g_log_len : cap;
    memcpy(out, g_log, n);
    memmove(g_log, g_log + n, g_log_len - n);
    g_log_len -= n;
    return n;
}

/* ===================== hw_hal_iface.h ===================== */

uint32_t hw_hal_tick_ms(void) { return g.tick_ms; }
void     hw_hal_delay_ms(uint32_t ms) { g.tick_ms += ms; }
void     hw_hal_delay_us(uint32_t us) {
    if (us >= 450u) {
        g.ow_in_presence  = true;
        g.ow_read_bit_idx = 0u;
    }
}
uint32_t hw_hal_mcu_uid_hash16(void) { return 0x1234u; }

uint32_t hw_hal_backup_read(uint8_t reg_idx) { return (reg_idx < 32u) ? g.backup_regs[reg_idx] : 0u; }
void     hw_hal_backup_write(uint8_t reg_idx, uint32_t value) {
    if (reg_idx < 32u) g.backup_regs[reg_idx] = value;
}

uint32_t hw_hal_reset_reason_flags(void) { return g.reset_flags; }
void     hw_hal_iwdg_start(uint32_t timeout_ms) { (void)timeout_ms; }
void     hw_hal_iwdg_kick(void) { g.iwdg_kicks++; }

uint8_t hw_hal_read_blk_sel_pin(void) {
    g.pg14_reads++;
    if (g.pg14_mode == 2u) return (uint8_t)(g.pg14_reads & 1u); /* дребезг */
    return g.pg14_mode ? 1u : 0u;
}

void hw_hal_led_set(uint8_t led_idx, bool on) {
    if (led_idx < 3u) g.leds[led_idx] = on;
}

void hw_hal_debug_uart_write(const uint8_t *data, size_t len) {
    if (!data) return;
    if (g_log_len + len > sizeof(g_log)) g_log_len = 0u; /* переполнение: начинаем заново */
    memcpy(g_log + g_log_len, data, len);
    g_log_len += len;
}

void     hw_hal_bus16_set_dir(bool write_to_board) { g.bus_dir_write = write_to_board; }
void     hw_hal_bus16_write(uint16_t word) { g.bus_data_out = word; }
uint16_t hw_hal_bus16_read(void) { return g.bus_data_in; }
void     hw_hal_bus_strobe_pulse(uint8_t pg_pin) {
    if (pg_pin < 16u) {
        g.latched[pg_pin] = g.bus_data_out;
        g.strobes[pg_pin]++;
    }
}
void hw_hal_bus_rd_enable(bool enable) { (void)enable; }

void    hw_hal_ow_drive_low(bool low) { (void)low; }
uint8_t hw_hal_ow_read_line(void) {
    if (g.ow_in_presence) {
        g.ow_in_presence = false;
        return g.ow_present ? 0u : 1u;
    }
    size_t byte_i = g.ow_read_bit_idx / 8u;
    size_t bit_i  = g.ow_read_bit_idx % 8u;
    g.ow_read_bit_idx++;
    if (byte_i >= 9u) return 1u;
    return (uint8_t)((g.ow_scratchpad[byte_i] >> bit_i) & 0x01u);
}

bool hw_hal_spi_transfer(uint8_t bus_id, uint8_t cs_idx, const uint8_t *tx, uint8_t *rx, size_t len) {
    g.last_spi_bus = bus_id;
    g.last_spi_len = (len < sizeof(g.last_spi_tx)) ? len : sizeof(g.last_spi_tx);
    if (tx) memcpy(g.last_spi_tx, tx, g.last_spi_len);
    if (bus_id == 0u && rx && len >= 2u && tx) {
        uint8_t  ch  = (uint8_t)((tx[0] >> 4) & 0x07u) + (uint8_t)((cs_idx & 1u) * 8u);
        uint16_t raw = g.adc_raw_ch[ch & 0x0Fu] & 0x0FFFu;
        uint16_t w   = (uint16_t)(raw << 4);
        rx[0] = (uint8_t)((w >> 8) & 0xFFu);
        rx[1] = (uint8_t)(w & 0xFFu);
    }
    return true;
}

void hw_hal_spi_le_pulse(uint8_t bus_id, uint8_t cs_idx) {
    (void)cs_idx;
    if (bus_id < 4u) g.spi_le[bus_id]++;
}

int hw_hal_uart_b_tx_rx(bool rs485_de, const uint8_t *tx, size_t tx_len,
                        uint8_t *rx, size_t rx_max, uint32_t timeout_ms) {
    (void)timeout_ms;
    g.last_uart_rs485_de = rs485_de;
    size_t n = (tx_len < sizeof(g.last_uart_tx) - 1u) ? tx_len : (sizeof(g.last_uart_tx) - 1u);
    if (tx && n > 0u) memcpy(g.last_uart_tx, tx, n);
    g.last_uart_tx[n] = '\0';
    g.last_uart_tx_len = n;
    if (!rx || rx_max == 0u) return 0;
    if (!rs485_de) {
        if (strncmp(g.last_uart_tx, ":SETATT:", 8u) == 0) {
            g.rudat_att_db = strtof(g.last_uart_tx + 8, NULL);
            return snprintf((char *)rx, rx_max, "1\r\n");
        }
        if (strncmp(g.last_uart_tx, ":ATT?", 5u) == 0) {
            return snprintf((char *)rx, rx_max, "%.2f\r\n", (double)g.rudat_att_db);
        }
        return 0;
    }
    if (tx_len >= 5u && tx[0] == 0xAAu && ugctl_crc16_check(tx, tx_len)) {
        uint8_t resp[8] = { 0x55u, tx[1], 0x00u, 0xA5u, 0u, 0u };
        size_t total = ugctl_crc16_append(resp, 4u, sizeof(resp));
        if (total <= rx_max) {
            memcpy(rx, resp, total);
            return (int)total;
        }
    }
    return 0;
}

void hw_hal_adc_cstart_pulse(uint8_t adc_idx) { (void)adc_idx; }
bool hw_hal_adc_eoc_ready(uint8_t adc_idx) { (void)adc_idx; return true; }
void hw_hal_dac_rst(bool active_low) { g.dac_rst_active = active_low; }
