#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct {
    int32_t x, y, width, height;
} EchoRect;

typedef struct {
    char *app_id;
    char *text;
    char *placeholder;
    EchoRect rect;
    bool secure;
    bool editable;
    uint64_t focus_id;
} EchoInput;

enum EchoSignal {
    EchoForeground, EchoFocus, EchoValue, EchoSelection, EchoImeStart,
    EchoImeChange, EchoImeEnd, EchoKey, EchoDelete, EchoEnter, EchoEscape, EchoOutsideClick
};

typedef void (*EchoSignalCallback)(int32_t);
typedef void (*EchoCtrlCallback)(uint8_t, uint8_t, bool, uint64_t);
typedef void (*EchoActionCallback)(int32_t, int32_t, int32_t);

typedef struct {
    const char *text;
    const char *language;
    const char *target_lang;
    const char *font;
    const char *app_id;
    uint32_t status, theme, opacity, lines, size;
    EchoRect anchor;
    int32_t input_width;
    bool pinned, read_only, echo_mode;
} EchoOverlay;

bool echo_ax_trusted(void);
bool echo_system_dark(void);
void echo_watch(EchoSignalCallback callback, EchoCtrlCallback control);
bool echo_read_input(EchoInput *out, bool copy);
bool echo_read_selection(EchoInput *out);
int32_t echo_has_selection(void);
bool echo_copy_clipboard(const uint8_t *text, size_t length);
void echo_free_input(EchoInput *input);
bool echo_replace_input(const uint8_t *text, size_t length,
                        const uint8_t *expected, size_t expected_length, const char *expected_app,
                        uint64_t expected_focus);
void echo_overlay_start(EchoActionCallback callback);
void echo_overlay_render(const EchoOverlay *overlay);
void echo_overlay_hide(bool fade);
bool echo_overlay_is_visible_and_outside(double cg_x, double cg_y);
