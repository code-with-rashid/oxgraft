In `services.yaml`, the `billing` service (not `billing-worker`) should run
5 replicas and use image `registry.local/app:1.5`.

Change only those two lines of the `billing` entry. Every other service keeps
2 replicas and image tag 1.4, and nothing else in the file may change.
