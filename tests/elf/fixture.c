// Offline DWARF fixture only. No peripheral setup, never flash this image.
#include "crc16.h"
volatile unsigned counter = 7;
volatile unsigned result;
int main(void) {
    result = ugctl_crc16_modbus((const uint8_t *)"123456789", 9);
    return ++counter;
}
void Reset_Handler(void) { main(); for (;;) {} }
__attribute__((section(".isr_vector"), used))
const uintptr_t vectors[16] = {0x20020000, (uintptr_t)Reset_Handler};
