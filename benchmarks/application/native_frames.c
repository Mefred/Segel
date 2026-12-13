#define _GNU_SOURCE
#include <SDL3/SDL.h>
#include <dlfcn.h>
#include <inttypes.h>
#include <stdio.h>

/* Used only inside the application's isolated dummy-video test process. */
bool SDL_UpdateTexture(SDL_Texture *texture, const SDL_Rect *rect, const void *pixels, int pitch) {
    typedef bool (*Update)(SDL_Texture *, const SDL_Rect *, const void *, int);
    Update update = (Update)dlsym(RTLD_NEXT, "SDL_UpdateTexture");
    if (!update || !update(texture, rect, pixels, pitch)) return false;
    float width, height;
    if (rect == NULL && pitch == 20 && SDL_GetTextureSize(texture, &width, &height)
        && width == 5 && height == 3) {
        const uint8_t *bytes = pixels;
        uint64_t hash = UINT64_C(0xcbf29ce484222325);
        for (unsigned i = 0; i < 60; ++i)
            hash = (hash ^ bytes[i]) * UINT64_C(0x100000001b3);
        printf("frame %016" PRIx64 "\n", hash);
    }
    return true;
}
