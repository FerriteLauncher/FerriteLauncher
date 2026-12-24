"""Wait until a server on this computer accepts connections.

    python3 -I wait_for_server.py <port> <pid of the server>

Fails when the server has ended, or does not answer for 30 seconds.
"""

import os
import socket
import sys
import time

port, pid = int(sys.argv[1]), int(sys.argv[2])
end = time.monotonic() + 30
while time.monotonic() < end:
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        sys.exit("the server has ended")
    try:
        socket.create_connection(("127.0.0.1", port), timeout=1).close()
        sys.exit(0)
    except OSError:
        time.sleep(0.05)
sys.exit("the server did not answer for 30 seconds")
