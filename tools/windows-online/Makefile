# 32-bit Windows client DLL for legitimate Rayman Legends copies.
# Output is gitignored (out/).
CC := i686-w64-mingw32-gcc
CFLAGS = -O2 -m32 -shared -static-libgcc -Wl,--enable-stdcall-fixup
all: out/uplay_r1_loader.dll
out/uplay_r1_loader.dll: uplay_r1_loader.c
	mkdir -p out
	$(CC) $(CFLAGS) -o $@ $< -lws2_32 -ladvapi32 -lbcrypt -lwinhttp
clean:
	rm -rf out
