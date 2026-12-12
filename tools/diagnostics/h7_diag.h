#ifndef H7_STUDIO_DIAG_H
#define H7_STUDIO_DIAG_H
#include <stdint.h>
/* Single writer in a task or superloop. Read-only snapshot for SWD.
 * UINT32_MAX means unavailable. Units are bytes, microseconds and permille. */
typedef struct {
    uint32_t magic, seq, mode, period_us, work_us, net_us, msp_min, heap_free, heap_min;
    uint32_t queue_used, mutex_waiters, pvd_count, irq[8];
    struct { uint32_t name[3], state, cpu_permille, stack_min; } task[6];
} h7_diag_t;
extern volatile h7_diag_t g_h7_diag;
void h7_diag_init(uint32_t rtos);
void h7_diag_cycle(uint32_t start_us, uint32_t end_us);
void h7_diag_task(unsigned slot, const char *name, uint32_t state, uint32_t cpu_permille, uint32_t stack_min);
static inline void h7_diag_begin(void) { g_h7_diag.seq++; }
static inline void h7_diag_end(void) { g_h7_diag.seq++; }
#endif
