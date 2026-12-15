/* Compile against the installed fork, then pipe nativeMathMarkdown output to stdin. */
#include "enrmrkd.h"
#include <stdio.h>

static int block(ENRMRKD_BLOCKTYPE type, void *detail, void *data) { return 0; }
static int enter(ENRMRKD_SPANTYPE type, void *detail, void *data) {
    if (type == ENRMRKD_SPAN_A) {
        ENRMRKD_ATTRIBUTE href = ((ENRMRKD_SPAN_A_DETAIL *) detail)->href;
        printf("<href>%.*s</href>", (int) href.size, href.text);
    }
    return 0;
}
static int span(ENRMRKD_SPANTYPE type, void *detail, void *data) { return 0; }
static int output(ENRMRKD_TEXTTYPE type, const char *text, ENRMRKD_SIZE size, void *data) {
    const char *tag = type == ENRMRKD_TEXT_LATEXMATH ? "math" : type == ENRMRKD_TEXT_CODE ? "code" : NULL;
    if (tag) printf("<%s>", tag);
    fwrite(text, 1, size, stdout);
    if (tag) printf("</%s>", tag);
    return 0;
}

int main(void) {
    char input[8192];
    size_t length = fread(input, 1, sizeof(input), stdin);
    if (length == sizeof(input) || ferror(stdin)) return 1;
    ENRMRKD_PARSER parser = {
        .flags = ENRMRKD_FLAG_NOHTMLSPANS | ENRMRKD_FLAG_SPOILERS | ENRMRKD_FLAG_TABLES |
            ENRMRKD_FLAG_TASKLISTS | ENRMRKD_FLAG_STRIKETHROUGH | ENRMRKD_FLAG_PERMISSIVEAUTOLINKS |
            ENRMRKD_FLAG_LATEXMATHSPANS | ENRMRKD_FLAG_ADMONITIONS,
        .enter_block = block, .leave_block = block, .enter_span = enter, .leave_span = span, .text = output
    };
    return enrmrkd_parse(input, length, &parser, NULL);
}
