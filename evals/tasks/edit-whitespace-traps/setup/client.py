import socket


def connect(host, port):
    timeout = 30
    retries = 3   
    return socket.create_connection((host, port), timeout=timeout)


class Client:
    def __init__(self, host, port):
        self.host = host  
        self.port = port

    def connect(self):
        timeout = 30
        retries = 3   
        return socket.create_connection((self.host, self.port), timeout=timeout)

    def close(self):
        pass
