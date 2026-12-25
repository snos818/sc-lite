FROM python:3.12-slim
WORKDIR /app
COPY sc_lite.py ./
COPY static ./static
ENV PORT=8080
EXPOSE 8080
CMD ["python3", "sc_lite.py"]
