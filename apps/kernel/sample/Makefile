CC = clang
CFLAGS = -Wall -Wextra -Wpedantic -Werror -std=c17 -g -Isrc
SRC = $(wildcard src/*.c)
OBJ = $(SRC:.c=.o)

all: words

words: $(OBJ)
	$(CC) $(CFLAGS) -o $@ $^

test: words
	./tests/run.sh

%.o: %.c src/table.h
	$(CC) $(CFLAGS) -c -o $@ $<

clean:
	rm -f words $(OBJ)

.PHONY: all test clean
