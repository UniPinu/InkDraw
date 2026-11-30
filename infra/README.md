# Infrastructure

Everything is code so agents can propose changes as pull requests; a human
approves every production apply.

| Path | What |
| --- | --- |
| `docker/rust.Dockerfile` | One image recipe for `ink-api`, `ink-room`, `ink-worker` (`--build-arg BIN=…`), distroless, non-root |
| `helm/inkwild` | API (Deployment + HPA), worker, and rooms as an Agones `Fleet` with a buffer `FleetAutoscaler`; secrets via External Secrets from AWS Secrets Manager |
| `terraform` | VPC, EKS (service and room node groups, Graviton), Aurora PostgreSQL, ElastiCache Valkey, Cloudflare R2, Secrets Manager |

Prerequisites in the cluster: Agones and the External Secrets Operator
(installed from their own charts), and a `ClusterSecretStore` named
`aws-secrets-manager`.

```powershell
docker build -f infra/docker/rust.Dockerfile --build-arg BIN=ink-api -t ink-api .
```

```powershell
terraform -chdir=infra/terraform plan -var-file=env/playtest.tfvars
```

```powershell
helm upgrade --install inkwild infra/helm/inkwild --set image.registry=<ecr-registry>
```

Not yet validated: this repository's machine had no Docker, Terraform or
Helm, so these files have been written against the providers' and charts'
documented interfaces but never planned or applied. Run `terraform validate`,
`helm lint` and a playtest-environment plan before anything else. Cloudflare
(DNS, WAF, Turnstile, Pages for the client) and Grafana/Sentry wiring are not
in here yet.
