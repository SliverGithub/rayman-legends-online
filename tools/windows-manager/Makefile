# 32-bit Windows manager GUI for the Rayman Legends private online server.
# Output is gitignored (out/).
CC := i686-w64-mingw32-gcc
CFLAGS := -O2 -m32 -mwindows -Wall -Wextra -static-libgcc
LDLIBS := -lwinhttp -lbcrypt -ladvapi32

all: out/RaymanLegendsManager.exe

out/RaymanLegendsManager.exe: manager.c
	mkdir -p out
	$(CC) $(CFLAGS) -o $@ $< $(LDLIBS)

clean:
	rm -rf out

.PHONY: all clean
