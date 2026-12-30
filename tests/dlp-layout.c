/* Prints the viewer protocol's constants and layouts as C sees them, for `desklab test quick`. */
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include "dlp.h"
#define C(x) printf("%s %d\n", #x, (int)(x))
#define S(t) printf("sizeof.%s %zu\n", #t, sizeof(struct t))
int main(void) {
	C(DLP_HELLO); C(DLP_FRAME_DONE); C(DLP_RELEASE); C(DLP_PRESENTED); C(DLP_OUTPUT); C(DLP_GLANCE);
	C(DLP_IMPORT); C(DLP_PRESENT); C(DLP_DESTROY); C(DLP_CURSOR);
	S(dlp_hello); S(dlp_frame_done); S(dlp_release); S(dlp_presented); S(dlp_output);
	S(dlp_import); S(dlp_present); S(dlp_destroy); S(dlp_cursor);
	return 0;
}
