/* CRC-32 (IEEE, as zlib's crc32), for comparing pixels across the VM boundary. */
#ifndef DLP_CRC32_H
#define DLP_CRC32_H
#include <stddef.h>
#include <stdint.h>

static uint32_t dlp_crc32(uint32_t crc, const void *data, size_t len) {
	static uint32_t table[256];
	if (!table[1])
		for (uint32_t i = 0; i < 256; i++) {
			uint32_t c = i;
			for (int k = 0; k < 8; k++)
				c = c & 1 ? 0xedb88320u ^ (c >> 1) : c >> 1;
			table[i] = c;
		}
	const uint8_t *p = data;
	crc = ~crc;
	while (len--)
		crc = table[(crc ^ *p++) & 0xff] ^ (crc >> 8);
	return ~crc;
}
#endif
