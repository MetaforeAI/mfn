package storage

import (
	"os"

	"golang.org/x/sys/unix"
)

func lockWAL(file *os.File) error {
	for {
		err := unix.Flock(int(file.Fd()), unix.LOCK_EX)
		if err != unix.EINTR {
			return err
		}
	}
}

func appendGroup(file *os.File, batch []*queued) (result error) {
	if err := lockWAL(file); err != nil {
		return err
	}
	defer func() {
		if err := unix.Flock(int(file.Fd()), unix.LOCK_UN); result == nil {
			result = err
		}
	}()
	for _, item := range batch {
		if _, err := file.Write(item.frame); err != nil {
			return err
		}
	}
	sequence, count := batch[len(batch)-1].event.Receipt.Sequence, uint64(len(batch))
	marker, err := encodeFrame(walRecord{Kind: "commit", Sequence: &sequence, Count: &count})
	if err != nil {
		return err
	}
	if _, err := file.Write(marker); err != nil {
		return err
	}
	return unix.Fdatasync(int(file.Fd()))
}
