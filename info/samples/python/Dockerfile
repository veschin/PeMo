ARG BASE_IMAGE=gitlab.example.com:4567/demo/ci-templates/python-3.12.10-astra-1.8.5

FROM $BASE_IMAGE AS builder


WORKDIR /code


COPY ./requirements.txt /code/requirements.txt

RUN apt update && \
    apt install -y g++ && \
    apt install -y build-essential zlib1g-dev libncurses5-dev libgdbm-dev libgdbm-compat-dev libnss3-dev libssl-dev libsqlite3-dev libreadline-dev libffi-dev curl libbz2-dev uuid-dev liblzma-dev libnsl-dev && \
    apt-get clean && \
    rm -rf /var/lib/apt/lists/* && \
    pip install --no-cache-dir --upgrade pip && \
    pip install --no-cache-dir setuptools==81.0.0 wheel Cython && \
    pip install --no-cache-dir --no-build-isolation youtokentome==1.0.6 && \
    pip install --no-cache-dir -r requirements.txt --extra-index-url https://download.pytorch.org/whl/cpu && \
    pip install --no-cache-dir huggingface-hub==0.23.2

COPY ./src /code/app


CMD ["fastapi", "run", "app/main.py", "--port", "8080"]