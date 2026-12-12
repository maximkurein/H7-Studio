ENTRY(Reset_Handler)
SECTIONS {
 .isr_vector 0x08000000 : { KEEP(*(.isr_vector)) }
 .text : { *(.text*) *(.rodata*) }
 .data 0x24000000 : AT(0x08001000) { *(.data*) }
 .bss (NOLOAD) : { *(.bss*) }
}
