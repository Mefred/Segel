// Loaded only into the two test executables. Forward all SDL operations,
// inject window-specific input and quit events, and mute the test stream.
#include <SDL3/SDL.h>
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static int frames, changes, pcm, sound;
static unsigned char previous[8192];

bool SDL_UpdateTexture(SDL_Texture *t, const SDL_Rect *r, const void *p,
                       int pitch) {
  bool (*update)(SDL_Texture *, const SDL_Rect *, const void *, int) =
      dlsym(RTLD_NEXT, "SDL_UpdateTexture");
  if (!update || !update(t, r, p, pitch))
    return false;
  float w, h;
  if (!r && pitch == 256 && SDL_GetTextureSize(t, &w, &h) && w == 64 &&
      h == 32) {
    if (frames && memcmp(p, previous, sizeof previous))
      changes++;
    memcpy(previous, p, sizeof previous);
  }
  return true;
}

bool SDL_PutAudioStreamData(SDL_AudioStream *s, const void *bytes, int len) {
  bool (*put)(SDL_AudioStream *, const void *, int) =
      dlsym(RTLD_NEXT, "SDL_PutAudioStreamData");
  if (!put || !SDL_SetAudioStreamGain(s, 0) || !put(s, bytes, len))
    return false;
  pcm += len;
  for (int i = 0; i < len; i++)
    sound += ((const unsigned char *)bytes)[i] != 0;
  return true;
}

bool SDL_RenderPresent(SDL_Renderer *r) {
  bool (*present)(SDL_Renderer *) = dlsym(RTLD_NEXT, "SDL_RenderPresent");
  if (!present || !present(r))
    return false;
  frames++;
  return true;
}

bool SDL_PollEvent(SDL_Event *e) {
  static int polls;
  bool (*poll)(SDL_Event *) = dlsym(RTLD_NEXT, "SDL_PollEvent");
  if (!poll)
    abort();
  if (poll(e))
    return true;
  polls++;
  if (polls == 4 || polls == 7) {
    SDL_Event ev = {0};
    ev.type = polls == 4 ? SDL_EVENT_KEY_DOWN : SDL_EVENT_KEY_UP;
    ev.key.down = polls == 4;
    int n;
    SDL_Window **windows = SDL_GetWindows(&n);
    if (!windows || n != 1)
      abort();
    ev.key.windowID = SDL_GetWindowID(windows[0]);
    SDL_free(windows);
    ev.key.scancode = SDL_SCANCODE_X;
    if (!SDL_PushEvent(&ev))
      abort();
  }
  if (polls == 32) {
    printf("%s %s %d %d %d %d\n", SDL_GetCurrentVideoDriver(),
           SDL_GetCurrentAudioDriver() ? SDL_GetCurrentAudioDriver() : "-",
           frames, changes, pcm, sound);
    fflush(stdout);
    SDL_Event quit = {.type = SDL_EVENT_QUIT};
    if (!SDL_PushEvent(&quit))
      abort();
  }
  return false;
}
