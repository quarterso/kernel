CC = gcc
CFLAGS = -Wall -Wextra -std=c17 -g

all: words

words: main.o table.o
	$(CC) -o $@ $^

test_table: test_table.o table.o
	$(CC) -o $@ $^

%.o: %.c table.h
	$(CC) $(CFLAGS) -c $<

test: words test_table
	./test_table

clean:
	rm -f *.o words test_table
