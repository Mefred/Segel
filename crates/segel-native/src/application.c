#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

#include "application_config.h"

#ifdef SEGEL_POLL
#include <SDL3/SDL.h>

static SDL_Window *window;
static bool open = true;
#ifdef SEGEL_PRESENT
static SDL_Renderer *renderer;
static SDL_Texture *texture;
#endif

static void close_video(void) {
#ifdef SEGEL_PRESENT
    if (texture) SDL_DestroyTexture(texture);
    if (renderer) SDL_DestroyRenderer(renderer);
#endif
    if (window) SDL_DestroyWindow(window);
    SDL_Quit();
}

static bool open_video(void) {
    const SDL_WindowFlags flags = WINDOW_RESIZABLE ? SDL_WINDOW_RESIZABLE : 0;
    if (!SDL_Init(SDL_INIT_VIDEO)) return false;
#ifdef SEGEL_PRESENT
    if (!SDL_CreateWindowAndRenderer(title, WINDOW_WIDTH, WINDOW_HEIGHT, flags,
                                     &window, &renderer)) return false;
    texture = SDL_CreateTexture(renderer, SDL_PIXELFORMAT_RGBA32,
                                SDL_TEXTUREACCESS_STREAMING, FRAME_WIDTH, FRAME_HEIGHT);
    if (!texture) return false;
    return SDL_SetTextureScaleMode(texture, SDL_SCALEMODE_NEAREST)
        && SDL_SetTextureBlendMode(texture, SDL_BLENDMODE_NONE)
        && SDL_SetRenderLogicalPresentation(renderer, FRAME_WIDTH, FRAME_HEIGHT,
                                            SDL_LOGICAL_PRESENTATION_LETTERBOX)
        && (!FRAME_VSYNC || SDL_SetRenderVSync(renderer, 1));
#else
    window = SDL_CreateWindow(title, WINDOW_WIDTH, WINDOW_HEIGHT, flags);
    return window != NULL;
#endif
}
#endif

#ifdef SEGEL_MONOTONIC_MS
static uint64_t origin;

static uint64_t clock_ms(void) {
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) != 0) return UINT64_MAX;
    return (uint64_t)now.tv_sec * 1000 + (uint64_t)now.tv_nsec / 1000000;
}
#endif

uint64_t __segel_application(uint32_t op, uint64_t value, const uint8_t *bytes, uint64_t count) {
    switch (op) {
#ifdef SEGEL_POLL
        case OP_POLL: {
            SDL_Event event;
            while (SDL_PollEvent(&event)) {
                if (event.type == SDL_EVENT_QUIT || event.type == SDL_EVENT_WINDOW_CLOSE_REQUESTED)
                    open = false;
            }
            return open;
        }
#endif
#ifdef SEGEL_PRESENT
        case OP_PRESENT:
            if (!open || count != FRAME_BYTES) return false;
            return SDL_UpdateTexture(texture, NULL, bytes, FRAME_WIDTH * 4)
                && SDL_RenderClear(renderer)
                && SDL_RenderTexture(renderer, texture, NULL, NULL)
                && SDL_RenderPresent(renderer);
#endif
#ifdef SEGEL_MONOTONIC_MS
        case OP_MONOTONIC_MS: {
            uint64_t now = clock_ms();
            return now == UINT64_MAX ? now : now - origin;
        }
#endif
#ifdef SEGEL_SLEEP_MS
        case OP_SLEEP_MS: {
            if (value > MAX_SLEEP_MS) return false;
            struct timespec remaining = {
                .tv_sec = (time_t)(value / 1000),
                .tv_nsec = (long)(value % 1000) * 1000000,
            };
            while (nanosleep(&remaining, &remaining) != 0)
                if (errno != EINTR) return false;
            return true;
        }
#endif
        default:
            abort();
    }
}

extern int segel_entry(void);
#ifdef SEGEL_STDOUT
extern int64_t __segel_ignore_sigpipe(void);
#endif

int main(void) {
#ifdef SEGEL_STDOUT
    if (__segel_ignore_sigpipe() != 0) return 126;
#endif
#ifdef SEGEL_POLL
    if (atexit(close_video) != 0) return 126;
    if (!open_video()) {
        fprintf(stderr, "Segel window startup: %s\n", SDL_GetError());
        return 126;
    }
#endif
#ifdef SEGEL_MONOTONIC_MS
    origin = clock_ms();
    if (origin == UINT64_MAX) return 126;
#endif
    return segel_entry();
}
