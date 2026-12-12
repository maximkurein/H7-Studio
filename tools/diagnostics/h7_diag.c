#include "h7_diag.h"
#include <string.h>
_Static_assert(sizeof(h7_diag_t)==56*4, "SWD ABI");
volatile h7_diag_t g_h7_diag;
static uint32_t previous, started;
void h7_diag_init(uint32_t rtos) {
    h7_diag_t v;
    memset(&v, 0xff, sizeof v);
    v.magic = 0x48374431;
    v.mode = !!rtos;
    v.seq = 0;
    started = 0;
    g_h7_diag = v;
}
void h7_diag_cycle(uint32_t start_us, uint32_t end_us) {
    g_h7_diag.work_us = end_us - start_us;
    if (started) g_h7_diag.period_us = start_us - previous;
    started = 1;
    previous = start_us;
}
void h7_diag_task(unsigned i, const char *name, uint32_t state, uint32_t cpu, uint32_t stack) {
    if (i>=6 || !name) return;
    uint32_t words[3] = {0};
    for (unsigned j=0; j<11 && name[j]; j++) ((unsigned char*)words)[j]=(unsigned char)name[j];
    for (unsigned j=0; j<3; j++) g_h7_diag.task[i].name[j]=words[j];
    g_h7_diag.task[i].state=state;
    g_h7_diag.task[i].cpu_permille=cpu;
    g_h7_diag.task[i].stack_min=stack;
}
