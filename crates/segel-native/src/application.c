#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#ifdef SEGEL_SDL
#include <SDL3/SDL.h>
#endif
#include "application_config.h"

#ifdef SEGEL_POLL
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
}

static bool open_video(void) {
    const SDL_WindowFlags flags = WINDOW_RESIZABLE ? SDL_WINDOW_RESIZABLE : 0;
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
    if (!window) return false;
    SDL_Surface *surface = SDL_GetWindowSurface(window);
    return surface && SDL_FillSurfaceRect(surface, NULL, SDL_MapSurfaceRGB(surface, 0, 0, 0))
        && SDL_UpdateWindowSurface(window);
#endif
}
#endif

#ifdef INPUT_ACTIONS
static bool keys[SDL_SCANCODE_COUNT];
static uint32_t held, pressed, released;

static void update_actions(void) {
    uint32_t next = 0;
    for (unsigned action = 0; action < INPUT_ACTIONS; ++action) {
        for (unsigned slot = 0; slot < 8 && bindings[action][slot]; ++slot) {
            if (keys[bindings[action][slot]]) {
                next |= UINT32_C(1) << action;
                break;
            }
        }
    }
    pressed |= next & ~held;
    released |= held & ~next;
    held = next;
}

static void input_event(const SDL_Event *event) {
    if (event->type == SDL_EVENT_WINDOW_FOCUS_LOST) {
        memset(keys, 0, sizeof(keys));
        update_actions();
    } else if (event->type == SDL_EVENT_KEY_DOWN || event->type == SDL_EVENT_KEY_UP) {
        const unsigned key = (unsigned)event->key.scancode;
        if (!event->key.repeat && key < SDL_SCANCODE_COUNT && event->key.windowID == SDL_GetWindowID(window)) {
            keys[key] = event->key.down;
            update_actions();
        }
    }
}
#endif

#ifdef SEGEL_SUBMIT_PCM
static SDL_AudioStream *audio;

static bool open_audio(void) {
    const SDL_AudioSpec spec = { .format = SDL_AUDIO_S16LE, .channels = AUDIO_CHANNELS, .freq = AUDIO_RATE };
    audio = SDL_OpenAudioDeviceStream(SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK, &spec, NULL, NULL);
    return audio && SDL_ResumeAudioStreamDevice(audio);
}
#endif

#ifdef SEGEL_SDL
static void close_sdl(void) {
#ifdef SEGEL_SUBMIT_PCM
    if (audio) SDL_DestroyAudioStream(audio);
#endif
#ifdef SEGEL_POLL
    close_video();
#endif
    SDL_Quit();
}

static bool open_sdl(void) {
    SDL_InitFlags flags = 0;
#ifdef SEGEL_POLL
    flags |= SDL_INIT_VIDEO;
#endif
#ifdef SEGEL_SUBMIT_PCM
    flags |= SDL_INIT_AUDIO;
#endif
    if (!SDL_Init(flags)) return false;
#ifdef SEGEL_POLL
    if (!open_video()) return false;
#endif
#ifdef SEGEL_SUBMIT_PCM
    if (!open_audio()) return false;
#endif
    return true;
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
#ifdef INPUT_ACTIONS
            pressed = released = 0;
#endif
            while (SDL_PollEvent(&event)) {
                if (event.type == SDL_EVENT_QUIT || event.type == SDL_EVENT_WINDOW_CLOSE_REQUESTED)
                    open = false;
#ifdef INPUT_ACTIONS
                input_event(&event);
#endif
            }
#ifdef INPUT_ACTIONS
            if (!open) {
                memset(keys, 0, sizeof(keys));
                update_actions();
            }
#endif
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
#ifdef INPUT_ACTIONS
        case OP_HELD:
            return value < INPUT_ACTIONS && ((held >> value) & 1);
        case OP_PRESSED:
            return value < INPUT_ACTIONS && ((pressed >> value) & 1);
        case OP_RELEASED:
            return value < INPUT_ACTIONS && ((released >> value) & 1);
#endif
#ifdef INPUT_GROUPS
        case OP_HELD_MASK: {
            if (value >= INPUT_GROUPS) return 0;
            uint32_t mask = 0;
            const uint8_t *members = groups[value];
            for (unsigned bit = 0; bit < 32 && members[bit]; ++bit)
                mask |= ((held >> (members[bit] - 1)) & UINT32_C(1)) << bit;
            return mask;
        }
#endif
#ifdef SEGEL_SUBMIT_PCM
        case OP_SUBMIT_PCM: {
            if (count > AUDIO_QUEUE_BYTES || count % AUDIO_FRAME_BYTES != 0) return false;
            const int queued = SDL_GetAudioStreamQueued(audio);
            if (queued < 0 || (uint64_t)queued + count > AUDIO_QUEUE_BYTES) return false;
            return count == 0 || SDL_PutAudioStreamData(audio, bytes, (int)count);
        }
        case OP_QUEUED_PCM_FRAMES: {
            const int queued = SDL_GetAudioStreamQueued(audio);
            return queued < 0 ? UINT32_MAX : ((uint64_t)queued + AUDIO_FRAME_BYTES - 1) / AUDIO_FRAME_BYTES;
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
#ifdef SEGEL_SDL
    if (atexit(close_sdl) != 0) return 126;
    if (!open_sdl()) {
        fprintf(stderr, "Segel application startup: %s\n", SDL_GetError());
        return 126;
    }
#endif
#ifdef SEGEL_MONOTONIC_MS
    origin = clock_ms();
    if (origin == UINT64_MAX) return 126;
#endif
    return segel_entry();
}
